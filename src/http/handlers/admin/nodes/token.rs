use laravel::model::update;
use laravel::prelude::*;

use super::{UpdatedNode, push_configuration};
use crate::models::{Node, daemon_token};

/// Replace the node's Wings token. The new one is sent to Wings with the old one, so a reachable node keeps
/// working; otherwise copy the new `config.yml` to it.
#[utoipa::path(
    put,
    path = "/api/v1/admin/nodes/{node}/token", operation_id = "resetNodeToken",
    tag = "admin",
    params(("node" = u64, Path)),
    responses((status = 200, body = UpdatedNode), (status = 404))
)]
pub async fn update(mut node: Node) -> laravel::Result<Json<UpdatedNode>> {
    let previous = node.clone();
    let (token_id, token) = daemon_token();
    update!(node {
        daemon_token_id: token_id,
        daemon_token: token
    })
    .await?;

    Ok(Json(push_configuration(&previous, node).await?))
}
