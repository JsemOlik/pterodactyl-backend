use laravel::prelude::*;
use laravel::stream::{self, StreamExt};
use serde::Serialize;
use utoipa::ToSchema;

use crate::models::Node;
use crate::wings;

const NODES_AT_ONCE: usize = 20;
/// A node that takes longer than this counts as offline, so one that's down doesn't hold up the rest.
const PATIENCE: std::time::Duration = std::time::Duration::from_secs(5);

#[derive(Serialize, ToSchema)]
pub struct NodeStatus {
    pub id: u64,
    /// Whether its Wings answers the panel right now.
    pub online: bool,
}

/// Ask every node's Wings whether it's up.
#[utoipa::path(
    get,
    path = "/api/v1/admin/nodes/status", operation_id = "listNodeStatuses",
    tag = "admin",
    responses((status = 200, body = Vec<NodeStatus>))
)]
pub async fn index() -> laravel::Result<Json<Vec<NodeStatus>>> {
    let nodes = Node::query().order_by(Node::id).get().await?;
    let statuses = stream::iter(nodes)
        .map(|node| async move {
            let answer = tokio::time::timeout(PATIENCE, wings::system_information(&node)).await;
            NodeStatus {
                id: node.id,
                online: matches!(answer, Ok(Ok(_))),
            }
        })
        .buffered(NODES_AT_ONCE)
        .collect()
        .await;

    Ok(Json(statuses))
}
