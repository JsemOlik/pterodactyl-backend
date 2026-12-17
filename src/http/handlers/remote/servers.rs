use laravel::prelude::*;
use serde::Serialize;

use laravel::str::Uuid;

use crate::models::{Node, Server, ServerTransfer};
use crate::wings;
use crate::wings::server::RawServer;

#[laravel::query]
pub struct ServerPage {
    /// Wings asks for page 0 first, and means page 1.
    #[default = 1]
    page: u64,
    #[default = 50]
    #[validate(min_value(1), max_value(500))]
    per_page: u64,
}

/// Laravel's old pagination `meta`, which Wings reads to fetch the remaining pages.
#[derive(Debug, PartialEq, Serialize)]
pub struct Meta {
    pub current_page: u64,
    pub from: Option<u64>,
    pub last_page: u64,
    pub per_page: u64,
    pub to: Option<u64>,
    pub total: u64,
}

impl Meta {
    pub fn new(page: u64, per_page: u64, total: u64, count: u64) -> Self {
        let first = (page - 1) * per_page + 1;
        Self {
            current_page: page,
            from: (count > 0).then_some(first),
            last_page: total.div_ceil(per_page).max(1),
            per_page,
            to: (count > 0).then(|| first + count - 1),
            total,
        }
    }
}

#[derive(Serialize)]
pub struct ServerList {
    pub data: Vec<RawServer>,
    pub meta: Meta,
}

/// The servers on the calling node, which Wings fetches when it boots.
pub async fn index(
    Authenticated(node): Authenticated<Node>,
    Query(query): Query<ServerPage>,
) -> laravel::Result<Json<ServerList>> {
    let page = query.page.max(1);
    let on_node = Server::query().filter(Server::node_id.eq(node.id));
    let total = on_node.clone().count().await?;
    let servers = on_node
        .order_by(Server::id)
        .for_page(page, query.per_page)
        .get()
        .await?;
    let data = wings::server::load(servers).await?;

    Ok(Json(ServerList {
        meta: Meta::new(page, query.per_page, total, data.len() as u64),
        data,
    }))
}

/// One server's configuration, which Wings fetches before starting or installing it. While the server moves, the
/// node it's moving to fetches it too.
pub async fn show(
    Authenticated(node): Authenticated<Node>,
    Params(uuid): Params<String>,
) -> laravel::Result<Json<RawServer>> {
    let server = find_for_node(&node, &uuid).await?;
    let mut servers = wings::server::load(vec![server]).await?;

    Ok(Json(servers.remove(0)))
}

/// The server with this UUID (or short id), which must be on the calling node.
pub async fn find_on_node(node: &Node, uuid: &str) -> laravel::Result<Server> {
    let server = find(uuid).await?;
    if server.node_id != node.id {
        return Err(laravel::abort_with(403, "This node doesn't run that server."));
    }

    Ok(server)
}

/// The server with this UUID (or short id), on the calling node or moving to it.
async fn find_for_node(node: &Node, uuid: &str) -> laravel::Result<Server> {
    let server = find(uuid).await?;
    if server.node_id == node.id {
        return Ok(server);
    }
    match ServerTransfer::active(server.id).await? {
        Some(transfer) if transfer.new_node_id == node.id => Ok(server),
        _ => Err(laravel::abort_with(403, "This node doesn't run that server.")),
    }
}

/// The server with this UUID or short id.
pub async fn find(uuid: &str) -> laravel::Result<Server> {
    let server = match uuid.parse::<Uuid>() {
        Ok(uuid) => Server::first_where(Server::uuid.eq(uuid)).await?,
        Err(_) => Server::first_where(Server::short_id.eq(uuid)).await?,
    };

    server.ok_or_else(|| laravel::abort_with(404, "The server doesn't exist."))
}

#[cfg(test)]
mod tests {
    use super::Meta;

    #[test]
    fn meta_matches_laravel_pagination() {
        assert_eq!(
            Meta::new(1, 50, 0, 0),
            Meta {
                current_page: 1,
                from: None,
                last_page: 1,
                per_page: 50,
                to: None,
                total: 0
            }
        );
        assert_eq!(
            Meta::new(2, 50, 120, 50),
            Meta {
                current_page: 2,
                from: Some(51),
                last_page: 3,
                per_page: 50,
                to: Some(100),
                total: 120
            }
        );
        assert_eq!(Meta::new(3, 50, 120, 20).to, Some(120));
    }
}
