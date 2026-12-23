//! How well a Minecraft server keeps up.

pub mod checks;

use laravel::http::NoContent;
use laravel::model::update;
use laravel::prelude::*;
use laravel::validation::ValidRequest;
use serde::Serialize;
use utoipa::ToSchema;

use crate::http::server_access::ClientServer;
use crate::performance::{self, LagSpike};
use crate::permissions::Permission;
use crate::wings;
use crate::workloads::Capability;

#[derive(Serialize, ToSchema)]
pub struct ServerPerformance {
    /// Whether the panel measures the TPS every five minutes while someone plays.
    pub record_tps: bool,
    /// When the game fell behind since it last started, newest first. At most 50.
    pub spikes: Vec<LagSpike>,
}

/// Whether the TPS is recorded, and the lag the game wrote about in its log.
#[utoipa::path(
    get,
    path = "/api/v1/servers/{server}/performance", operation_id = "getMyServerPerformance",
    tag = "servers",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    responses(
        (status = 200, body = ServerPerformance),
        (status = 403),
        (status = 404, description = "No such server, or it doesn't run Minecraft: Java Edition"),
        (status = 409),
        (status = 502)
    )
)]
pub async fn show(access: ClientServer) -> laravel::Result<Json<ServerPerformance>> {
    allowed(&access)?;
    let spikes = performance::spikes(&access.node, &access.server)
        .await
        .map_err(|error| wings::error(&access.node, &access.server, error))?;

    Ok(Json(ServerPerformance {
        record_tps: access.server.record_tps,
        spikes,
    }))
}

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct PerformanceInput {
    #[validate(required)]
    record_tps: bool,
}

/// Turn recording the TPS on or off. It types a command into the console every five minutes while someone plays, since
/// the game tells it nowhere else.
#[utoipa::path(
    put,
    path = "/api/v1/servers/{server}/performance", operation_id = "updateMyServerPerformance",
    tag = "servers",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    request_body = PerformanceInput,
    responses(
        (status = 204),
        (status = 403),
        (status = 404, description = "No such server, or it doesn't run Minecraft: Java Edition"),
        (status = 409),
        (status = 422)
    )
)]
pub async fn update(mut access: ClientServer, input: ValidRequest<PerformanceInput>) -> laravel::Result<NoContent> {
    allowed(&access)?;
    if access.server.record_tps == input.record_tps {
        return Ok(NoContent);
    }
    update!(access.server {
        record_tps: input.record_tps
    })
    .await?;
    let event = if input.record_tps {
        "server:performance.record"
    } else {
        "server:performance.stop-recording"
    };
    access.activity(event, input.request()).log().await?;

    Ok(NoContent)
}

fn allowed(access: &ClientServer) -> laravel::Result<()> {
    access.authorize(Permission::ControlConsole)?;
    if access.server.capabilities().contains(&Capability::Performance) {
        Ok(())
    } else {
        Err(laravel::abort_with(404, "The panel can't measure this game."))
    }
}
