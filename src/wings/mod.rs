//! Calls from the panel to a node's Wings API.

use laravel::http::client::{self, PendingRequest};
use laravel::prelude::*;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::models::{Configuration, Node};

/// A request to the node's Wings, signed with its token.
fn wings(node: &Node) -> PendingRequest {
    client::base_url(node.connection_address())
        .token(node.daemon_token.as_str())
        .accept_json()
        .timeout(10.seconds())
        .ensure_successful()
}

/// What `GET /api/system` reports about the machine Wings runs on.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SystemInformation {
    pub architecture: String,
    pub cpu_count: u32,
    pub kernel_version: String,
    pub os: String,
    /// The Wings version.
    pub version: String,
}

pub async fn system_information(node: &Node) -> Result<SystemInformation, client::Error> {
    wings(node).get("/api/system").await?.json()
}

/// Sends Wings its new settings. Wings writes them to `config.yml` and applies what it can without a restart.
pub async fn update_configuration(node: &Node, configuration: &Configuration) -> Result<(), client::Error> {
    wings(node).post("/api/update").json(configuration).await?;

    Ok(())
}
