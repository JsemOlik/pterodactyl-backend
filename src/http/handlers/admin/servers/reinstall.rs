use laravel::model::update;
use laravel::prelude::*;

use super::{ServerResource, find};
use crate::models::{Node, Server, ServerStatus};
use crate::wings;

/// Run the egg's install script again. The server's files are kept.
#[utoipa::path(
    post,
    path = "/api/v1/admin/servers/{server}/reinstall", operation_id = "reinstallServer",
    tag = "admin",
    params(("server" = u64, Path)),
    responses(
        (status = 202, body = ServerResource),
        (status = 404),
        (status = 409, description = "The server is suspended, installing, or restoring a backup"),
        (status = 502, description = "Wings couldn't be reached, so nothing changed")
    )
)]
pub async fn store(mut server: Server) -> laravel::Result<(StatusCode, Json<ServerResource>)> {
    match server.status {
        Some(ServerStatus::Suspended) => return Err(laravel::abort_with(409, "Unsuspend the server first.")),
        Some(ServerStatus::Installing | ServerStatus::RestoringBackup) => {
            return Err(laravel::abort_with(
                409,
                "Wait for the server to finish installing or restoring first.",
            ));
        }
        _ => {}
    }

    let node = Node::find_or_fail(server.node_id).await?;
    let previous = server.status;
    update!(server {
        status: Some(ServerStatus::Installing)
    })
    .await?;

    if let Err(error) = wings::reinstall_server(&node, &server).await {
        tracing::warn!(server = server.id, %error, "Wings couldn't reinstall the server");
        update!(server { status: previous }).await?;
        return Err(laravel::abort_with(
            502,
            format!("Couldn't reach Wings on {}, so nothing changed.", node.name),
        ));
    }

    Ok((StatusCode::ACCEPTED, Json(find(server.id).await?)))
}
