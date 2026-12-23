use laravel::http::client;
use laravel::prelude::*;
use serde::Serialize;
use utoipa::ToSchema;

use super::allowed;
use crate::http::server_access::ClientServer;
use crate::performance::{
    self, LagCause,
    tps::{self, Failure, Reading},
};
use crate::wings;

#[derive(Serialize, ToSchema)]
pub struct PerformanceCheck {
    pub reading: Reading,
    /// Whether the game falls behind, or is about to.
    pub lagging: bool,
    /// What's likely to slow it down, when it's lagging.
    pub causes: Vec<LagCause>,
}

/// Measure the server right now, and say what's likely to slow it down. The panel types the game's own command into
/// the console and reads the answer, so the server has to be running.
#[utoipa::path(
    post,
    path = "/api/v1/servers/{server}/performance/checks", operation_id = "checkMyServerPerformance",
    tag = "servers",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    responses(
        (status = 200, body = PerformanceCheck),
        (status = 403),
        (status = 404, description = "No such server, or it doesn't run Minecraft: Java Edition"),
        (status = 409, description = "The server isn't running, or can't be used right now"),
        (status = 422, description = "This version of the game can't be measured"),
        (status = 502, description = "The game didn't answer, or Wings couldn't be reached")
    )
)]
pub async fn store(access: ClientServer) -> laravel::Result<Json<PerformanceCheck>> {
    allowed(&access)?;
    let (node, server) = (&access.node, &access.server);
    let refused = |error: client::Error| wings::error(node, server, error);

    let details = wings::server_details(node, server).await.map_err(refused)?;
    if details.state != "running" {
        return Err(laravel::abort_with(
            409,
            "Start the server first, and wait until it's ready.",
        ));
    }
    let reading = tps::measure(node, server).await.map_err(|failure| match failure {
        Failure::Unsupported => laravel::abort_with(
            422,
            "This server has no command to measure it with. Paper, Spigot, Forge and NeoForge do, and others since \
             Minecraft 1.20.3.",
        ),
        Failure::NoAnswer => laravel::abort_with(
            502,
            "The game didn't answer in time. It may still be starting, or be stuck.",
        ),
        Failure::Wings(error) => refused(error),
        Failure::Other(error) => error,
    })?;
    let lagging = performance::is_lagging(&reading);
    let causes = if lagging {
        performance::causes(node, server, &reading).await.map_err(refused)?
    } else {
        Vec::new()
    };

    Ok(Json(PerformanceCheck {
        reading,
        lagging,
        causes,
    }))
}
