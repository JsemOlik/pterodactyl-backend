//! Calls from the panel to a node's Wings API.

pub mod files;
pub mod jwt;
pub mod server;

use laravel::http::client::{self, PendingRequest};
use laravel::prelude::*;
use laravel::str::Uuid;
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

/// Disconnects the user's websockets and SFTP sessions on these servers, so changed permissions take effect at once.
pub async fn deauthorize_user(node: &Node, user: Uuid, servers: &[Uuid]) -> Result<(), client::Error> {
    wings(node)
        .post("/api/deauthorize-user")
        .json(serde_json::json!({ "user": user, "servers": servers }))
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

/// What Wings reports about a server right now.
#[derive(serde::Deserialize)]
pub struct ServerDetails {
    pub state: String,
    pub is_suspended: bool,
    pub utilization: Utilization,
}

#[derive(serde::Deserialize, Default)]
pub struct Utilization {
    #[serde(default)]
    pub memory_bytes: u64,
    #[serde(default)]
    pub memory_limit_bytes: u64,
    #[serde(default)]
    pub cpu_absolute: f64,
    #[serde(default)]
    pub disk_bytes: i64,
    #[serde(default)]
    pub network: Network,
    #[serde(default)]
    pub uptime: i64,
}

#[derive(serde::Deserialize, Default)]
pub struct Network {
    #[serde(default)]
    pub rx_bytes: u64,
    #[serde(default)]
    pub tx_bytes: u64,
}

pub async fn server_details(node: &Node, server: &Server) -> Result<ServerDetails, client::Error> {
    wings(node).get(format!("/api/servers/{}", server.uuid)).await?.json()
}

/// Sends `action` (`start`, `stop`, `restart`, or `kill`). Wings answers before the action finishes.
pub async fn power(node: &Node, server: &Server, action: &str) -> Result<(), client::Error> {
    wings(node)
        .post(format!("/api/servers/{}/power", server.uuid))
        .json(serde_json::json!({ "action": action }))
        .await?;

    Ok(())
}

/// Types `command` into the server's console. Wings refuses with a 502 when the server isn't running.
pub async fn send_command(node: &Node, server: &Server, command: &str) -> Result<(), client::Error> {
    wings(node)
        .post(format!("/api/servers/{}/commands", server.uuid))
        .json(serde_json::json!({ "commands": [command] }))
        .await?;

    Ok(())
}
