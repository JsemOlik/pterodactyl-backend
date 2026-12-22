use laravel::prelude::*;

use crate::crashes::{self, Crash};
use crate::http::server_access::ClientServer;
use crate::permissions::Permission;
use crate::wings;
use crate::workloads::Capability;

/// Why the server crashed in the last day, or nothing if it didn't. For Minecraft servers.
#[utoipa::path(
    get,
    path = "/api/v1/servers/{server}/crash", operation_id = "getMyServerCrash",
    tag = "servers",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    responses(
        (status = 200, body = Option<Crash>),
        (status = 403),
        (status = 404, description = "No such server, or its game's crashes can't be read"),
        (status = 409),
        (status = 502)
    )
)]
pub async fn show(access: ClientServer) -> laravel::Result<Json<Option<Crash>>> {
    access.authorize(Permission::FileReadContent)?;
    let (node, server) = (&access.node, &access.server);
    if !server.capabilities().contains(&Capability::Crashes) {
        return Err(laravel::abort_with(404, "The panel can't read this game's crashes."));
    }

    let refused = |error| wings::error(node, server, error);
    let details = wings::server_details(node, server).await.map_err(refused)?;
    let since = laravel::now().timestamp() - 24.hours();
    let unasked = crashes::last_unasked(server, since).await?;
    let crash = crashes::diagnose(node, server, details.state != "offline", since, unasked)
        .await
        .map_err(refused)?;

    Ok(Json(crash))
}
