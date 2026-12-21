use laravel::prelude::*;

use crate::http::server_access::ServerAccess;
use crate::stats::{self, StatsHistory, StatsRange};

#[laravel::query]
pub struct StatsFilters {
    #[default]
    range: StatsRange,
}

/// What the server used over time. The panel records running servers every minute and keeps it for 30 days.
#[utoipa::path(
    get,
    path = "/api/v1/servers/{server}/stats", operation_id = "getMyServerStats",
    tag = "servers",
    params(
        ("server" = String, Path, description = "The server's UUID or short id"),
        ("range" = inline(Option<StatsRange>), Query, description = "How far back (default `day`)"),
    ),
    responses((status = 200, body = StatsHistory), (status = 404))
)]
pub async fn show(access: ServerAccess, Query(filters): Query<StatsFilters>) -> laravel::Result<Json<StatsHistory>> {
    Ok(Json(stats::history(&access.server, filters.range).await?))
}
