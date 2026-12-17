//! Moving servers between nodes. The old node's Wings stops the server and streams its files to the new node's
//! Wings, which reports back. Only then does the server move over; until then it stays where it was.

use laravel::db::{self, Json};
use laravel::model::{create, update};

use crate::models::{Allocation, Node, Server, ServerStatus, ServerTransfer};
use crate::wings;

/// Why the server can't be moved right now, if it can't.
pub fn conflict(server: &Server) -> Option<&'static str> {
    if !server.is_installed() || server.status == Some(ServerStatus::Installing) {
        return Some("Wait for the server to finish installing first.");
    }
    match server.status {
        Some(ServerStatus::InstallFailed | ServerStatus::ReinstallFailed) => {
            Some("The server's install failed. Reinstall it before moving it.")
        }
        Some(ServerStatus::RestoringBackup) => Some("Wait for the server to finish restoring a backup first."),
        _ => None,
    }
}

/// Starts moving the server to `target`, onto `allocation` and `additional` there, which the caller checked are
/// free and on that node. The allocations are held for the server straight away. When the old node's Wings can't
/// start sending, the transfer fails and they're let go.
pub async fn start(
    server_id: u64,
    target: &Node,
    allocation: &Allocation,
    additional: &[Allocation],
) -> laravel::Result<ServerTransfer> {
    let new_ids: Vec<u64> = std::iter::once(allocation.id)
        .chain(additional.iter().map(|allocation| allocation.id))
        .collect();

    let (transfer, server) = db::transaction(async |_| {
        let server = Server::query()
            .filter(Server::id.eq(server_id))
            .with(Server::allocations)
            .lock_for_update()
            .first_or_fail()
            .await?;
        if let Some(conflict) = conflict(&server) {
            return Err(laravel::abort_with(409, conflict));
        }
        if ServerTransfer::active(server.id).await?.is_some() {
            return Err(laravel::abort_with(409, "The server is already being moved."));
        }

        let old_additional: Vec<u64> = server
            .allocations
            .iter()
            .map(|allocation| allocation.id)
            .filter(|id| *id != server.allocation_id)
            .collect();
        let transfer = create!(ServerTransfer {
            server_id: server.id,
            old_node_id: server.node_id,
            new_node_id: target.id,
            old_allocation_id: server.allocation_id,
            new_allocation_id: allocation.id,
            old_additional_allocation_ids: Json(old_additional),
            new_additional_allocation_ids: Json(new_ids[1..].to_vec()),
        })
        .await?;
        // Held now, so no other server gets them while the files move.
        let claimed = Allocation::query()
            .filter(
                Allocation::id.is_in(new_ids.clone())
                    & Allocation::node_id.eq(target.id)
                    & Allocation::server_id.is_null(),
            )
            .update()
            .server_id(Some(server.id))
            .await?;
        if claimed != new_ids.len() as u64 {
            return Err(laravel::abort_with(
                409,
                "Another server took one of the allocations. Pick others.",
            ));
        }

        Ok((transfer, server))
    })
    .await?;

    let source = Node::find_or_fail(server.node_id).await?;
    let sent = async {
        let token = wings::jwt::transfer(target, server.uuid)?;
        wings::transfer_server(&source, &server, target, &token)
            .await
            .map_err(|error| wings::error(&source, &server, error))
    };
    if let Err(error) = sent.await {
        fail(&transfer).await?;
        return Err(error);
    }

    Ok(transfer)
}

/// The new node has the server: it moves there, the old allocations are let go, and the old node deletes its copy.
pub async fn complete(transfer: &ServerTransfer) -> laravel::Result<()> {
    let server = db::transaction(async |_| {
        let mut server = Server::query()
            .filter(Server::id.eq(transfer.server_id))
            .lock_for_update()
            .first_or_fail()
            .await?;
        if !finish(transfer, true).await? {
            return Err(laravel::abort_with(409, "The transfer has already ended."));
        }
        Allocation::query()
            .filter(Allocation::id.is_in(transfer.old_allocation_ids()) & Allocation::server_id.eq(server.id))
            .update()
            .server_id(None::<u64>)
            .await?;
        update!(server {
            node_id: transfer.new_node_id,
            allocation_id: transfer.new_allocation_id,
        })
        .await?;

        Ok(server)
    })
    .await?;

    // The new node fetched the configuration while the server still had its old allocation; it fetches it again.
    let new_node = Node::find_or_fail(transfer.new_node_id).await?;
    if let Err(error) = wings::sync_server(&new_node, &server).await {
        tracing::warn!(server = server.id, %error, "couldn't sync a moved server on its new node");
    }
    // Aimed at the old node, so the copy that just arrived stays.
    let old_node = Node::find_or_fail(transfer.old_node_id).await?;
    if let Err(error) = wings::delete_server(&old_node, &server).await {
        tracing::warn!(server = server.id, %error, "couldn't delete a moved server from its old node");
    }

    Ok(())
}

/// The transfer didn't work: the server stays where it was, and the allocations held on the new node are let go.
/// Cancelling makes Wings report a failure too, so a transfer that has already ended is left alone.
pub async fn fail(transfer: &ServerTransfer) -> laravel::Result<()> {
    db::transaction(async |_| {
        if !finish(transfer, false).await? {
            return Ok(());
        }
        Allocation::query()
            .filter(Allocation::id.is_in(transfer.new_allocation_ids()) & Allocation::server_id.eq(transfer.server_id))
            .update()
            .server_id(None::<u64>)
            .await?;

        Ok(())
    })
    .await
}

/// Records how the transfer ended, unless it already has; returns whether this call did.
async fn finish(transfer: &ServerTransfer, successful: bool) -> laravel::Result<bool> {
    let ended = ServerTransfer::query()
        .filter(ServerTransfer::id.eq(transfer.id) & ServerTransfer::successful.is_null())
        .update()
        .successful(Some(successful))
        .await?;

    Ok(ended > 0)
}
