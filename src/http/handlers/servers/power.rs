use laravel::http::NoContent;
use laravel::prelude::*;
use laravel::validation::ValidRequest;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::http::server_access::ClientServer;
use crate::permissions::Permission;
use crate::wings;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Signal {
    Start,
    Stop,
    Restart,
    /// Stops the server at once, without its stop command.
    Kill,
}

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct PowerInput {
    #[validate(required)]
    signal: Signal,
}

/// Start, stop, restart, or kill the server. Wings answers before the server has changed state; the websocket
/// reports the change.
#[utoipa::path(
    post,
    path = "/api/v1/servers/{server}/power", operation_id = "sendMyServerPower",
    tag = "servers",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    request_body = PowerInput,
    responses(
        (status = 204),
        (status = 403),
        (status = 404),
        (status = 409),
        (status = 502, description = "Wings couldn't be reached")
    )
)]
pub async fn store(access: ClientServer, input: ValidRequest<PowerInput>) -> laravel::Result<NoContent> {
    let (permission, action, event) = match input.signal {
        Signal::Start => (Permission::ControlStart, "start", "server:power.start"),
        Signal::Stop => (Permission::ControlStop, "stop", "server:power.stop"),
        Signal::Restart => (Permission::ControlRestart, "restart", "server:power.restart"),
        Signal::Kill => (Permission::ControlStop, "kill", "server:power.kill"),
    };
    access.authorize(permission)?;

    wings::power(&access.node, &access.server, action)
        .await
        .map_err(|error| {
            tracing::warn!(server = access.server.id, %error, "Wings couldn't change the server's power state");
            laravel::abort_with(502, format!("Couldn't reach Wings on {}.", access.node.name))
        })?;
    access.activity(event, input.request()).log().await?;

    Ok(NoContent)
}
