//! Calls from the panel to a node's Wings API.

pub mod files;
pub mod jwt;
pub mod server;

use std::collections::HashMap;

use laravel::http::client::{self, PendingRequest};
use laravel::prelude::*;
use laravel::str::Uuid;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::models::{Backup, Configuration, Node, Server};

/// The response for a failed request to Wings. Wings' own refusals (a missing file, a path outside the server, a full
/// disk) keep their status and message; Wings failing gives a 502 with what it said, and no answer a 502 saying so.
pub fn error(node: &Node, server: &Server, error: client::Error) -> laravel::Error {
    #[derive(Deserialize)]
    struct WingsError {
        error: String,
    }

    tracing::warn!(server = server.id, %error, "a request to Wings failed");
    let client::Error::Status(response) = &error else {
        return laravel::abort_with(502, format!("Couldn't reach Wings on {}.", node.name));
    };
    let message = response.json::<WingsError>().map(|body| body.error).ok();
    match response.status().as_u16() {
        status @ (400 | 404 | 409 | 413 | 422) => laravel::abort_with(
            if status == 400 { 422 } else { status },
            message.unwrap_or_else(|| "Wings refused the request.".to_owned()),
        ),
        _ => laravel::abort_with(
            502,
            match message {
                Some(message) => format!("Wings on {} couldn't do that: {message}", node.name),
                None => format!("Wings on {} couldn't do that.", node.name),
            },
        ),
    }
}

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

/// Has the old node's Wings stop the server and send it to the new node's. Wings answers at once and sends in the
/// background; the new node reports how it went.
pub async fn transfer_server(source: &Node, server: &Server, target: &Node, token: &str) -> Result<(), client::Error> {
    wings(source)
        .post(format!("/api/servers/{}/transfer", server.uuid))
        .json(serde_json::json!({
            "server_id": server.uuid.to_string(),
            "url": format!("{}/api/transfers", target.connection_address()),
            "token": format!("Bearer {token}"),
            "server": { "uuid": server.uuid.to_string(), "start_on_completion": false },
        }))
        .await?;

    Ok(())
}

/// Stops the old node's Wings sending the server. It then reports the transfer failed.
pub async fn cancel_transfer(source: &Node, server: &Server) -> Result<(), client::Error> {
    wings(source)
        .delete(format!("/api/servers/{}/transfer", server.uuid))
        .await?;

    Ok(())
}

/// What Wings reports about a server right now.
#[derive(Clone, serde::Deserialize)]
pub struct ServerDetails {
    pub state: String,
    pub is_suspended: bool,
    pub utilization: Utilization,
}

#[derive(Clone, serde::Deserialize, Default)]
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

#[derive(Clone, serde::Deserialize, Default)]
pub struct Network {
    #[serde(default)]
    pub rx_bytes: u64,
    #[serde(default)]
    pub tx_bytes: u64,
}

pub async fn server_details(node: &Node, server: &Server) -> Result<ServerDetails, client::Error> {
    wings(node).get(format!("/api/servers/{}", server.uuid)).await?.json()
}

/// The same for every server on the node, by UUID.
pub async fn all_server_details(node: &Node) -> Result<HashMap<Uuid, ServerDetails>, client::Error> {
    #[derive(Deserialize)]
    struct Listed {
        configuration: Identity,
        #[serde(flatten)]
        details: ServerDetails,
    }
    #[derive(Deserialize)]
    struct Identity {
        uuid: Uuid,
    }

    let servers: Vec<Listed> = wings(node).get("/api/servers").await?.json()?;

    Ok(servers
        .into_iter()
        .map(|server| (server.configuration.uuid, server.details))
        .collect())
}

/// Sends `action` (`start`, `stop`, `restart`, or `kill`). Wings answers before the action finishes.
pub async fn power(node: &Node, server: &Server, action: &str) -> Result<(), client::Error> {
    wings(node)
        .post(format!("/api/servers/{}/power", server.uuid))
        .json(serde_json::json!({ "action": action }))
        .await?;

    Ok(())
}

/// The last 100 lines the server's container wrote, oldest first.
pub async fn console(node: &Node, server: &Server) -> Result<Vec<String>, client::Error> {
    #[derive(Deserialize)]
    struct Logs {
        data: Option<Vec<String>>,
    }

    let logs: Logs = wings(node)
        .get(format!("/api/servers/{}/logs", server.uuid))
        .await?
        .json()?;

    Ok(logs.data.unwrap_or_default())
}

/// Types `command` into the server's console. Wings refuses with a 502 when the server isn't running.
pub async fn send_command(node: &Node, server: &Server, command: &str) -> Result<(), client::Error> {
    wings(node)
        .post(format!("/api/servers/{}/commands", server.uuid))
        .json(serde_json::json!({ "commands": [command] }))
        .await?;

    Ok(())
}

/// Starts a backup. Wings archives the files in the background and reports back to `/api/remote/backups/{uuid}`.
pub async fn create_backup(node: &Node, server: &Server, backup: &Backup) -> Result<(), client::Error> {
    wings(node)
        .post(format!("/api/servers/{}/backup", server.uuid))
        .json(serde_json::json!({
            "adapter": backup.disk.adapter(),
            "uuid": backup.uuid,
            "ignore": backup.ignored_files.0.join("\n"),
        }))
        .await?;

    Ok(())
}

/// Replaces the server's files with the backup's. `download_url` is where Wings fetches an S3 backup from.
pub async fn restore_backup(
    node: &Node,
    server: &Server,
    backup: &Backup,
    truncate: bool,
    download_url: Option<&str>,
) -> Result<(), client::Error> {
    wings(node)
        .post(format!("/api/servers/{}/backup/{}/restore", server.uuid, backup.uuid))
        .json(serde_json::json!({
            "adapter": backup.disk.adapter(),
            "truncate_directory": truncate,
            "download_url": download_url.unwrap_or_default(),
        }))
        .await?;

    Ok(())
}

/// Deletes a backup stored on the node. One Wings doesn't have is already gone.
pub async fn delete_backup(node: &Node, server: &Server, backup: &Backup) -> Result<(), client::Error> {
    match wings(node)
        .delete(format!("/api/servers/{}/backup/{}", server.uuid, backup.uuid))
        .await
    {
        Err(client::Error::Status(response)) if response.status() == 404 => Ok(()),
        result => result.map(|_| ()),
    }
}
