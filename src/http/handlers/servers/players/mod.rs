//! A Minecraft server's players.

pub mod actions;
pub mod history;
pub mod lists;

use laravel::cache;
use laravel::prelude::*;
use laravel::time::ToSpan;

use crate::http::server_access::ClientServer;
use crate::minecraft::{self, PlayerCount};
use crate::models::Allocation;
use crate::workloads::Capability;

/// How many players are on a Minecraft: Java Edition server, out of how many it allows. The panel asks the server
/// itself with the game's server list ping, at most every 15 seconds.
#[utoipa::path(
    get,
    path = "/api/v1/servers/{server}/players", operation_id = "getMyServerPlayers",
    tag = "servers",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    responses(
        (status = 200, body = PlayerCount),
        (status = 404, description = "The server doesn't run Minecraft: Java Edition"),
        (status = 409),
        (status = 502, description = "The server didn't answer, usually because it isn't running")
    )
)]
pub async fn show(access: ClientServer) -> laravel::Result<Json<PlayerCount>> {
    supported(&access)?;
    let server = &access.server;
    let (host, port) = address(&access).await?;

    let key = format!("server_players:{}", server.uuid);
    let players = cache::remember(&key, 15.seconds(), async || {
        minecraft::player_count(&host, port).await.map_err(|error| {
            tracing::debug!(server = server.id, %error, "couldn't ping the Minecraft server");
            laravel::abort_with(502, "The server didn't answer. It may be offline or still starting.")
        })
    })
    .await?;

    Ok(Json(players))
}

fn supported(access: &ClientServer) -> laravel::Result<()> {
    if access.server.capabilities().contains(&Capability::Players) {
        Ok(())
    } else {
        Err(laravel::abort_with(
            404,
            "This server's game doesn't report its players.",
        ))
    }
}

/// Where the game listens.
async fn address(access: &ClientServer) -> laravel::Result<(String, u16)> {
    let allocation = Allocation::find_or_fail(access.server.allocation_id).await?;

    minecraft::address(&access.node, &allocation)
        .ok_or_else(|| laravel::abort_with(404, "The server has no valid port."))
}
