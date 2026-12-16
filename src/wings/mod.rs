//! Calls from the panel to a node's Wings API.

pub mod server;

use laravel::http::client::{self, PendingRequest};
use laravel::prelude::*;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::models::{Configuration, Node, Server};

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

/// Asks Wings to create the server: it fetches the configuration from the panel, then installs it.
pub async fn create_server(node: &Node, server: &Server, start_on_completion: bool) -> Result<(), client::Error> {
    wings(node)
        .post("/api/servers")
        .json(serde_json::json!({
            "uuid": server.uuid.to_string(),
            "start_on_completion": start_on_completion,
        }))
        .await?;

    Ok(())
}

/// Has Wings fetch the server's configuration again, so changes like new limits or a suspension apply.
pub async fn sync_server(node: &Node, server: &Server) -> Result<(), client::Error> {
    wings(node).post(format!("/api/servers/{}/sync", server.uuid)).await?;

    Ok(())
}

/// Runs the install script again, keeping the server's files.
pub async fn reinstall_server(node: &Node, server: &Server) -> Result<(), client::Error> {
    wings(node)
        .post(format!("/api/servers/{}/reinstall", server.uuid))
        .await?;

    Ok(())
}

/// Stops the server and deletes its container and files. A server Wings doesn't know is already gone.
pub async fn delete_server(node: &Node, server: &Server) -> Result<(), client::Error> {
    match wings(node).delete(format!("/api/servers/{}", server.uuid)).await {
        Err(client::Error::Status(response)) if response.status() == 404 => Ok(()),
        result => result.map(|_| ()),
    }
}
