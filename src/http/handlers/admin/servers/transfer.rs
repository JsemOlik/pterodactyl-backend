use laravel::prelude::*;
use laravel::validation::invalid;
use utoipa::ToSchema;

use super::{ServerResource, find};
use crate::models::{Allocation, Node, Server, ServerTransfer};
use crate::servers::free_allocations;
use crate::{transfers, wings};

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct StartTransfer {
    /// The node to move to.
    #[validate(required)]
    node_id: u64,
    /// The server's primary allocation there. It must be free.
    #[validate(required)]
    allocation_id: u64,
    /// More free allocations there to give it.
    #[serde(default)]
    #[validate(max_items(100))]
    additional_allocation_ids: Vec<u64>,
}

/// Move a server to another node. Its old node's Wings stops it and sends its files to the new node's; the
/// server moves over once they've arrived. Until then `transfer` on the server says it's going.
#[utoipa::path(
    post,
    path = "/api/v1/admin/servers/{server}/transfer", operation_id = "startServerTransfer",
    tag = "admin",
    params(("server" = u64, Path)),
    request_body = StartTransfer,
    responses(
        (status = 202, body = ServerResource),
        (status = 404),
        (status = 409, description = "The server is installing, restoring a backup, or already moving"),
        (status = 422),
        (status = 502, description = "The old node's Wings couldn't start sending, so nothing changed")
    )
)]
pub async fn store(
    server: Server,
    Valid(input): Valid<StartTransfer>,
) -> laravel::Result<(StatusCode, Json<ServerResource>)> {
    if ServerTransfer::active(server.id).await?.is_some() {
        return Err(laravel::abort_with(409, "The server is already being moved."));
    }
    if let Some(conflict) = transfers::conflict(&server) {
        return Err(laravel::abort_with(409, conflict));
    }
    let Some(target) = Node::find(input.node_id).await? else {
        invalid!(node_id => "Pick a node.");
    };
    if target.id == server.node_id {
        invalid!(node_id => "The server is already on this node.");
    }
    if target.maintenance_mode {
        invalid!(node_id => "This node is in maintenance.");
    }

    let Some(allocation) = Allocation::find(input.allocation_id).await? else {
        invalid!(allocation_id => "Pick an allocation.");
    };
    if allocation.node_id != target.id {
        invalid!(allocation_id => "This allocation is on another node.");
    }
    if allocation.server_id.is_some() {
        invalid!(allocation_id => "Another server uses this allocation.");
    }
    let additional = free_allocations(
        "additional_allocation_ids",
        &input.additional_allocation_ids,
        target.id,
        &[allocation.id],
    )
    .await?;

    if !target.has_room(server.memory, server.disk).await? {
        invalid!(node_id => "This node doesn't have enough memory and disk left for the server.");
    }

    transfers::start(server.id, &target, &allocation, &additional).await?;

    Ok((StatusCode::ACCEPTED, Json(find(server.id).await?)))
}

/// Stop moving a server. The old node's Wings is asked to stop sending; the server stays where it was either way,
/// so a transfer stuck on a node that's gone can be given up on.
#[utoipa::path(
    delete,
    path = "/api/v1/admin/servers/{server}/transfer", operation_id = "cancelServerTransfer",
    tag = "admin",
    params(("server" = u64, Path)),
    responses(
        (status = 200, body = ServerResource),
        (status = 404),
        (status = 409, description = "The server isn't being moved")
    )
)]
pub async fn destroy(server: Server) -> laravel::Result<Json<ServerResource>> {
    let Some(transfer) = ServerTransfer::active(server.id).await? else {
        return Err(laravel::abort_with(409, "The server isn't being moved."));
    };

    let source = Node::find_or_fail(transfer.old_node_id).await?;
    if let Err(error) = wings::cancel_transfer(&source, &server).await {
        tracing::warn!(server = server.id, %error, "couldn't cancel a transfer on the old node");
    }
    transfers::fail(&transfer).await?;

    Ok(Json(find(server.id).await?))
}
