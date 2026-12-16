use laravel::cache;
use laravel::prelude::*;
use laravel::time::ToSpan;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::http::server_access::ClientServer;
use crate::wings;

#[derive(Serialize, Deserialize, ToSchema)]
pub struct Usage {
    pub memory_bytes: u64,
    pub memory_limit_bytes: u64,
    /// Percent of one thread, so 200 is two full threads.
    pub cpu_absolute: f64,
    pub disk_bytes: i64,
    pub network_rx_bytes: u64,
    pub network_tx_bytes: u64,
    /// Milliseconds since the server started.
    pub uptime: i64,
}

/// The server's state and use, for the server list. Open consoles get live numbers over the websocket.
#[derive(Serialize, Deserialize, ToSchema)]
pub struct ServerResources {
    /// `offline`, `starting`, `running`, or `stopping`.
    pub current_state: String,
    pub is_suspended: bool,
    pub resources: Usage,
}

/// What the server is doing and using, refreshed at most every 20 seconds.
#[utoipa::path(
    get,
    path = "/api/v1/servers/{server}/resources", operation_id = "getMyServerResources",
    tag = "servers",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    responses(
        (status = 200, body = ServerResources),
        (status = 404),
        (status = 409),
        (status = 502, description = "Wings couldn't be reached")
    )
)]
pub async fn show(access: ClientServer) -> laravel::Result<Json<ServerResources>> {
    let key = format!("server_resources:{}", access.server.uuid);
    let resources = cache::remember(&key, 20.seconds(), async || {
        let details = wings::server_details(&access.node, &access.server)
            .await
            .map_err(|error| {
                tracing::warn!(server = access.server.id, %error, "couldn't get the server's resources from Wings");
                laravel::abort_with(502, format!("Couldn't reach Wings on {}.", access.node.name))
            })?;
        let usage = details.utilization;

        Ok(ServerResources {
            current_state: details.state,
            is_suspended: details.is_suspended,
            resources: Usage {
                memory_bytes: usage.memory_bytes,
                memory_limit_bytes: usage.memory_limit_bytes,
                cpu_absolute: usage.cpu_absolute,
                disk_bytes: usage.disk_bytes,
                network_rx_bytes: usage.network.rx_bytes,
                network_tx_bytes: usage.network.tx_bytes,
                uptime: usage.uptime,
            },
        })
    })
    .await?;

    Ok(Json(resources))
}
