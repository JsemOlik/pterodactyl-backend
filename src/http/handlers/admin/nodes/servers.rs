use laravel::prelude::*;
use laravel::str::Uuid;
use serde::Serialize;
use utoipa::ToSchema;

use crate::models::{Node, Server};
use crate::wings;

/// One of the node's servers, and what it's using right now.
#[derive(Serialize, ToSchema)]
pub struct NodeServer {
    pub id: u64,
    #[schema(value_type = String, format = Uuid)]
    pub uuid: Uuid,
    pub name: String,
    /// `offline`, `starting`, `running` or `stopping`. Empty when Wings doesn't know the server.
    pub state: Option<String>,
    /// Percent of one thread, so 200 is two full threads.
    pub cpu: f64,
    /// Bytes.
    pub memory: u64,
    /// Bytes, also while it's off.
    pub disk: i64,
    /// Percent of one thread, or 0 for no limit.
    pub cpu_limit: i32,
    /// Megabytes, or 0 for no limit.
    pub memory_limit: u64,
    /// Megabytes, or 0 for no limit.
    pub disk_limit: u64,
}

/// The node's servers, and what each is using right now.
#[utoipa::path(
    get,
    path = "/api/v1/admin/nodes/{node}/servers", operation_id = "listNodeServers",
    tag = "admin",
    params(("node" = u64, Path)),
    responses((status = 200, body = Vec<NodeServer>), (status = 404), (status = 502, description = "Wings couldn't be reached"))
)]
pub async fn index(node: Node) -> laravel::Result<Json<Vec<NodeServer>>> {
    let details = wings::all_server_details(&node).await.map_err(|error| {
        tracing::info!(node = node.id, %error, "couldn't reach Wings");
        laravel::abort_with(502, "Couldn't reach Wings on this node.")
    })?;
    let servers = Server::query()
        .filter(Server::node_id.eq(node.id))
        .order_by(Server::name)
        .order_by(Server::id)
        .get()
        .await?;

    Ok(Json(
        servers
            .into_iter()
            .map(|server| {
                let details = details.get(&server.uuid);
                let usage = details.map(|details| details.utilization.clone()).unwrap_or_default();
                NodeServer {
                    id: server.id,
                    uuid: server.uuid,
                    name: server.name,
                    state: details.map(|details| details.state.clone()),
                    cpu: usage.cpu_absolute,
                    memory: usage.memory_bytes,
                    disk: usage.disk_bytes,
                    cpu_limit: server.cpu,
                    memory_limit: server.memory,
                    disk_limit: server.disk,
                }
            })
            .collect(),
    ))
}
