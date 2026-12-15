use laravel::prelude::*;

use crate::models::Node;
use crate::wings::{self, SystemInformation};

/// Ask the node's Wings about its machine. Doubles as a check that Wings is up and has the right token.
#[utoipa::path(
    get,
    path = "/api/v1/admin/nodes/{node}/system-information", operation_id = "getNodeSystemInformation",
    tag = "admin",
    params(("node" = u64, Path)),
    responses((status = 200, body = SystemInformation), (status = 404), (status = 502, description = "Wings couldn't be reached or refused the request"))
)]
pub async fn show(node: Node) -> laravel::Result<Json<SystemInformation>> {
    match wings::system_information(&node).await {
        Ok(information) => Ok(Json(information)),
        Err(error) => {
            tracing::info!(node = node.id, %error, "couldn't reach Wings");
            Err(laravel::abort_with(502, "Couldn't reach Wings on this node."))
        }
    }
}
