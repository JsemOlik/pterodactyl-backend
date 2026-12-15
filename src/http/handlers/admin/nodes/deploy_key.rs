use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::Serialize;
use utoipa::ToSchema;

use crate::models::{DeployKey, Node, User};

#[derive(Serialize, ToSchema)]
pub struct DeployKeyResource {
    /// Shown only once.
    pub token: String,
    #[schema(value_type = String, format = DateTime)]
    pub expires_at: Timestamp,
    /// Run on the node to write Wings' `config.yml`.
    pub command: String,
}

/// A key that lets `wings configure` fetch this node's configuration for the next hour.
#[utoipa::path(
    post,
    path = "/api/v1/admin/nodes/{node}/deploy-key", operation_id = "createNodeDeployKey",
    tag = "admin",
    params(("node" = u64, Path)),
    responses((status = 201, body = DeployKeyResource), (status = 404))
)]
pub async fn store(
    Authenticated(user): Authenticated<User>,
    node: Node,
) -> laravel::Result<(StatusCode, Json<DeployKeyResource>)> {
    let (key, token) = DeployKey::issue(&node, &user).await?;
    let panel_url = laravel::config().app.url.trim_end_matches('/').to_owned();

    Ok((
        StatusCode::CREATED,
        Json(DeployKeyResource {
            command: format!(
                "sudo wings configure --panel-url {panel_url} --token {token} --node {}",
                node.id
            ),
            token,
            expires_at: key.expires_at,
        }),
    ))
}
