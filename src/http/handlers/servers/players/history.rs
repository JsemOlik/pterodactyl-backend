use laravel::prelude::*;

use super::supported;
use crate::http::server_access::ClientServer;
use crate::permissions::Permission;
use crate::player_history::{self, PlayerHistory, PlayerHistoryRange};

#[laravel::query]
pub struct PlayerHistoryFilters {
    #[default]
    range: PlayerHistoryRange,
}

/// Who played, when and for how long. The panel looks every minute, and keeps it for a year. Very short visits can be
/// missed, and so can players on a busy server, since the game names only 12 of them at a time.
#[utoipa::path(
    get,
    path = "/api/v1/servers/{server}/players/history", operation_id = "getMyServerPlayerHistory",
    tag = "servers",
    params(
        ("server" = String, Path, description = "The server's UUID or short id"),
        ("range" = inline(Option<PlayerHistoryRange>), Query, description = "How far back (default `week`)"),
    ),
    responses(
        (status = 200, body = PlayerHistory),
        (status = 403),
        (status = 404, description = "No such server, or it doesn't run Minecraft: Java Edition"),
        (status = 409)
    )
)]
pub async fn show(
    access: ClientServer,
    Query(filters): Query<PlayerHistoryFilters>,
) -> laravel::Result<Json<PlayerHistory>> {
    access.authorize(Permission::ControlConsole)?;
    supported(&access)?;

    Ok(Json(player_history::history(&access.server, filters.range).await?))
}
