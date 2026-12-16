use laravel::db;
use laravel::model::update;
use laravel::prelude::*;

use super::{ServerResource, find};
use crate::models::{Node, Server, ServerStatus};
use crate::wings;

/// Suspend a server: Wings stops it, and its owner and subusers lose access until it's unsuspended.
#[utoipa::path(
    put,
    path = "/api/v1/admin/servers/{server}/suspension", operation_id = "suspendServer",
    tag = "admin",
    params(("server" = u64, Path)),
    responses(
        (status = 200, body = ServerResource),
        (status = 404),
        (status = 409, description = "The server is installing or restoring a backup"),
        (status = 502, description = "Wings couldn't be reached, so nothing changed")
    )
)]
pub async fn store(server: Server) -> laravel::Result<Json<ServerResource>> {
    match server.status {
        Some(ServerStatus::Suspended) => return Ok(Json(find(server.id).await?)),
        Some(ServerStatus::Installing | ServerStatus::RestoringBackup) => {
            return Err(laravel::abort_with(
                409,
                "Wait for the server to finish installing or restoring first.",
            ));
        }
        _ => {}
    }

    set_status(server, Some(ServerStatus::Suspended)).await
}

/// Unsuspend a server.
#[utoipa::path(
    delete,
    path = "/api/v1/admin/servers/{server}/suspension", operation_id = "unsuspendServer",
    tag = "admin",
    params(("server" = u64, Path)),
    responses(
        (status = 200, body = ServerResource),
        (status = 404),
        (status = 502, description = "Wings couldn't be reached, so nothing changed")
    )
)]
pub async fn destroy(server: Server) -> laravel::Result<Json<ServerResource>> {
    if !server.is_suspended() {
        return Ok(Json(find(server.id).await?));
    }

    set_status(server, None).await
}

/// Saves the status only once Wings has synced it.
async fn set_status(mut server: Server, status: Option<ServerStatus>) -> laravel::Result<Json<ServerResource>> {
    let node = Node::find_or_fail(server.node_id).await?;

    db::transaction(async |_| {
        update!(server { status }).await?;
        if let Err(error) = wings::sync_server(&node, &server).await {
            tracing::warn!(server = server.id, %error, "Wings couldn't apply the suspension");
            return Err(laravel::abort_with(
                502,
                format!("Couldn't reach Wings on {}, so nothing changed.", node.name),
            ));
        }
        Ok(())
    })
    .await?;

    Ok(Json(find(server.id).await?))
}
