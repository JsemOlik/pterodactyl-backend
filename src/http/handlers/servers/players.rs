use laravel::cache;
use laravel::prelude::*;
use laravel::time::ToSpan;

use crate::http::server_access::ClientServer;
use crate::minecraft::{self, PlayerCount};
use crate::models::{Allocation, Egg};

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
    let server = &access.server;
    // Minecraft: Java Edition eggs, and only they, ask players to accept the EULA.
    let egg = Egg::find_or_fail(server.egg_id).await?;
    if !egg.features.0.iter().any(|feature| feature == "eula") {
        return Err(laravel::abort_with(
            404,
            "This server's game doesn't report its players.",
        ));
    }
    let allocation = Allocation::find_or_fail(server.allocation_id).await?;
    // Bound to every address, the server answers on the node's.
    let host = if allocation.ip.is_unspecified() {
        access.node.fqdn.clone()
    } else {
        allocation.ip.to_string()
    };
    let port = u16::try_from(allocation.port).map_err(|_| laravel::abort_with(404, "The server has no valid port."))?;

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
