use laravel::prelude::*;
use serde::Serialize;
use utoipa::ToSchema;

use crate::http::server_access::ServerAccess;
use crate::models::{Scheme, ServerStatus};
use crate::permissions::Permission;
use crate::wings::jwt;

/// What the browser needs to open the server's console on Wings.
#[derive(Serialize, ToSchema)]
pub struct WebsocketCredentials {
    /// Sent as `{"event": "auth", "args": [token]}` once connected. It lasts ten minutes; Wings sends
    /// `token expiring` before then, and the browser fetches a new one.
    pub token: String,
    pub socket: String,
}

#[utoipa::path(
    get,
    path = "/api/v1/servers/{server}/websocket", operation_id = "getMyServerWebsocket",
    tag = "servers",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    responses((status = 200, body = WebsocketCredentials), (status = 403), (status = 404), (status = 409))
)]
pub async fn show(access: ServerAccess) -> laravel::Result<Json<WebsocketCredentials>> {
    // Staff may watch an install or restore, but nobody gets into a suspended server or one on a node in
    // maintenance.
    if let Some(conflict) = access.conflict() {
        let watching =
            access.staff && !access.node.maintenance_mode && access.server.status != Some(ServerStatus::Suspended);
        if !watching {
            return Err(laravel::abort_with(409, conflict));
        }
    }
    access.authorize(Permission::WebsocketConnect)?;

    let scheme = match access.node.scheme {
        Scheme::Http => "ws",
        Scheme::Https => "wss",
    };
    let socket = format!(
        "{scheme}://{}:{}/api/servers/{}/ws",
        access.node.fqdn, access.node.daemon_listen, access.server.uuid
    );
    let token = jwt::websocket(
        &access.node,
        &access.user,
        access.server.uuid,
        access.websocket_permissions(),
    )?;

    Ok(Json(WebsocketCredentials { token, socket }))
}
