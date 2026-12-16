use laravel::http::Request;
use laravel::prelude::*;

use super::{ServerResource, resource};
use crate::http::server_access::ClientServer;
use crate::permissions::Permission;

/// Run the egg's install script again. The server's files are kept, though the script may overwrite some.
#[utoipa::path(
    post,
    path = "/api/v1/servers/{server}/reinstall", operation_id = "reinstallMyServer",
    tag = "servers",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    responses(
        (status = 202, body = ServerResource),
        (status = 403),
        (status = 404),
        (status = 409),
        (status = 502, description = "Wings couldn't be reached, so nothing changed")
    )
)]
pub async fn store(mut access: ClientServer, request: Request) -> laravel::Result<(StatusCode, Json<ServerResource>)> {
    access.authorize(Permission::SettingsReinstall)?;

    let node = access.node.clone();
    access.0.server.reinstall(&node).await?;
    access.activity("server:settings.reinstall", &request).log().await?;

    Ok((StatusCode::ACCEPTED, Json(resource(&access).await?)))
}
