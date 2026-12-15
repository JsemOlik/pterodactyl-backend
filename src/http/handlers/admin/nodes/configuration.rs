use laravel::prelude::*;
use serde::Serialize;
use utoipa::ToSchema;

use crate::models::Node;

#[derive(Serialize, ToSchema)]
pub struct NodeConfigurationResource {
    /// The panel's part of Wings' `/etc/pterodactyl/config.yml`, token included.
    pub yaml: String,
}

/// The `config.yml` to install Wings with. It holds the node's secret token.
#[utoipa::path(
    get,
    path = "/api/v1/admin/nodes/{node}/configuration", operation_id = "getNodeConfiguration",
    tag = "admin",
    params(("node" = u64, Path)),
    responses((status = 200, body = NodeConfigurationResource), (status = 404))
)]
pub async fn show(node: Node) -> laravel::Result<Json<NodeConfigurationResource>> {
    let configuration = node.configuration(&laravel::config().app.url).await?;
    let yaml = serde_norway::to_string(&configuration).map_err(|error| laravel::Error::new(500, error))?;

    Ok(Json(NodeConfigurationResource { yaml }))
}
