use laravel::prelude::*;

use crate::models::Node;
use crate::stats::StatsRange;
use crate::stats::nodes::{self, NodeStatsHistory};

#[laravel::query]
pub struct NodeStatsFilters {
    #[default]
    range: StatsRange,
}

/// What the node's servers used together over time. Recorded every minute and kept for 30 days.
#[utoipa::path(
    get,
    path = "/api/v1/admin/nodes/{node}/stats", operation_id = "getNodeStats",
    tag = "admin",
    params(
        ("node" = u64, Path),
        ("range" = inline(Option<StatsRange>), Query, description = "How far back (default `day`)"),
    ),
    responses((status = 200, body = NodeStatsHistory), (status = 404))
)]
pub async fn show(node: Node, Query(filters): Query<NodeStatsFilters>) -> laravel::Result<Json<NodeStatsHistory>> {
    Ok(Json(nodes::history(&node, filters.range).await?))
}
