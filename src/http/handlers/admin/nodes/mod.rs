use laravel::http::NoContent;
use laravel::model::{create, update};
use laravel::pagination::Paginator;
use laravel::prelude::*;
use laravel::str::Uuid;
use laravel::time::Timestamp;
use laravel::validation::invalid;
use serde::Serialize;
use url::Host;
use utoipa::ToSchema;

use crate::models::{Location, Node, Scheme, Server, daemon_token};
use crate::openapi::Page;
use crate::wings;

pub mod allocations;
pub mod configuration;
pub mod deploy_key;
pub mod system_information;
pub mod token;

#[derive(Serialize, ToSchema)]
pub struct NodeLocation {
    pub id: u64,
    pub short: String,
}

#[derive(Serialize, ToSchema)]
pub struct NodeResource {
    pub id: u64,
    #[schema(value_type = String, format = Uuid)]
    pub uuid: Uuid,
    pub name: String,
    pub description: Option<String>,
    pub location: NodeLocation,
    pub public: bool,
    pub fqdn: String,
    pub scheme: Scheme,
    pub behind_proxy: bool,
    pub maintenance_mode: bool,
    /// Megabytes.
    pub memory: u64,
    /// A percentage on top of `memory`, or -1 for no limit.
    pub memory_overallocate: i32,
    /// Megabytes.
    pub disk: u64,
    /// A percentage on top of `disk`, or -1 for no limit.
    pub disk_overallocate: i32,
    /// The largest file upload Wings accepts, in megabytes.
    pub upload_size: i32,
    pub daemon_listen: i32,
    pub daemon_sftp: i32,
    pub daemon_base: String,
    #[schema(value_type = String, format = DateTime)]
    pub created_at: Timestamp,
    #[schema(value_type = String, format = DateTime)]
    pub updated_at: Timestamp,
}

impl From<Node> for NodeResource {
    fn from(node: Node) -> Self {
        let location = node.location.try_loaded().map_or_else(
            || NodeLocation {
                id: node.location_id,
                short: String::new(),
            },
            |location| NodeLocation {
                id: location.id,
                short: location.short.clone(),
            },
        );

        Self {
            id: node.id,
            uuid: node.uuid,
            name: node.name,
            description: node.description,
            location,
            public: node.public,
            fqdn: node.fqdn,
            scheme: node.scheme,
            behind_proxy: node.behind_proxy,
            maintenance_mode: node.maintenance_mode,
            memory: node.memory,
            memory_overallocate: node.memory_overallocate,
            disk: node.disk,
            disk_overallocate: node.disk_overallocate,
            upload_size: node.upload_size,
            daemon_listen: node.daemon_listen,
            daemon_sftp: node.daemon_sftp,
            daemon_base: node.daemon_base,
            created_at: node.created_at,
            updated_at: node.updated_at,
        }
    }
}

#[laravel::query]
pub struct NodeFilters {
    /// Matches the name or the FQDN.
    search: Option<String>,
    location_id: Option<u64>,
    #[default = 50]
    #[validate(min_value(1), max_value(100))]
    per_page: u64,
}

#[utoipa::path(
    get,
    path = "/api/v1/admin/nodes", operation_id = "listNodes",
    tag = "admin",
    params(
        ("search" = Option<String>, Query, description = "Matches the name or the FQDN"),
        ("location_id" = Option<u64>, Query),
        ("page" = Option<u64>, Query, description = "Page number, from 1"),
        ("per_page" = Option<u64>, Query, description = "Nodes per page, 1 to 100 (default 50)"),
    ),
    responses((status = 200, body = Page<NodeResource>))
)]
pub async fn index(Query(filters): Query<NodeFilters>) -> laravel::Result<Json<Paginator<NodeResource>>> {
    let search = filters
        .search
        .as_deref()
        .map(str::trim)
        .filter(|search| !search.is_empty());

    let nodes = Node::query()
        .when_some(search, |query, search| {
            query.filter(Node::name.contains(search) | Node::fqdn.contains(search))
        })
        .when_some(filters.location_id, |query, location_id| {
            query.filter(Node::location_id.eq(location_id))
        })
        .with(Node::location)
        .order_by(Node::name)
        .order_by(Node::id)
        .paginate(filters.per_page)
        .await?
        .map(NodeResource::from);

    Ok(Json(nodes))
}

/// A node's settings. Creating and updating take the full set.
#[laravel::input(fills = Node)]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct NodeInput {
    #[validate(required, regex(r"\A[\w .-]{1,100}\z"))]
    name: String,
    #[validate(max_length(2000))]
    description: Option<String>,
    #[validate(required, exists(Location::id))]
    location_id: u64,
    /// Whether automatic deployment may place servers here.
    public: bool,
    /// The domain name (or, over plain HTTP, the IP address) the panel and browsers reach Wings on.
    #[validate(required, max_length(191))]
    fqdn: String,
    scheme: Scheme,
    /// Wings sits behind a proxy that terminates TLS, so it serves plain HTTP itself.
    behind_proxy: bool,
    maintenance_mode: bool,
    /// Megabytes.
    #[validate(required, min_value(1))]
    memory: u64,
    /// A percentage on top of `memory`, or -1 for no limit.
    #[validate(min_value(-1))]
    memory_overallocate: i32,
    /// Megabytes.
    #[validate(required, min_value(1))]
    disk: u64,
    /// A percentage on top of `disk`, or -1 for no limit.
    #[validate(min_value(-1))]
    disk_overallocate: i32,
    /// The largest file upload Wings accepts, in megabytes.
    #[validate(min_value(1), max_value(1_048_576))]
    upload_size: i32,
    #[validate(min_value(1), max_value(65535))]
    daemon_listen: i32,
    #[validate(min_value(1), max_value(65535))]
    daemon_sftp: i32,
    /// Where Wings keeps server files.
    #[validate(required, max_length(191), regex(r"\A/[\w.\-/]+\z"))]
    daemon_base: String,
}

impl NodeInput {
    /// Checks the address, which the rules above can't express.
    fn check_fqdn(&mut self) -> laravel::Result<()> {
        self.fqdn = self.fqdn.trim().to_lowercase();

        match Host::parse(&self.fqdn) {
            Err(_) => invalid!(fqdn => "Enter a domain name or an IP address, without a scheme or port."),
            Ok(Host::Domain(_)) => Ok(()),
            Ok(Host::Ipv4(_) | Host::Ipv6(_)) if self.scheme == Scheme::Https && !self.behind_proxy => {
                invalid!(fqdn => "HTTPS needs a domain name: certificates aren't issued for IP addresses.")
            }
            Ok(_) => Ok(()),
        }
    }
}

#[utoipa::path(
    post,
    path = "/api/v1/admin/nodes", operation_id = "createNode",
    tag = "admin",
    request_body = NodeInput,
    responses((status = 201, body = NodeResource), (status = 422))
)]
pub async fn store(Valid(mut input): Valid<NodeInput>) -> laravel::Result<(StatusCode, Json<NodeResource>)> {
    input.check_fqdn()?;
    let (token_id, token) = daemon_token();

    let node = create!(Node {
        uuid: laravel::str::uuid(),
        daemon_token_id: token_id,
        daemon_token: token,
        ..input
    })
    .await?;

    Ok((StatusCode::CREATED, Json(find(node.id).await?)))
}

#[utoipa::path(
    get,
    path = "/api/v1/admin/nodes/{node}", operation_id = "getNode",
    tag = "admin",
    params(("node" = u64, Path)),
    responses((status = 200, body = NodeResource), (status = 404))
)]
pub async fn show(node: Node) -> laravel::Result<Json<NodeResource>> {
    Ok(Json(find(node.id).await?))
}

/// The node after a change, and whether its Wings took the new settings.
#[derive(Serialize, ToSchema)]
pub struct UpdatedNode {
    pub node: NodeResource,
    /// `false` when Wings couldn't be reached. The change is saved either way; Wings picks it up once its
    /// `config.yml` is updated and it's restarted.
    pub wings_updated: bool,
}

/// Change a node's settings and send them to its Wings.
#[utoipa::path(
    put,
    path = "/api/v1/admin/nodes/{node}", operation_id = "updateNode",
    tag = "admin",
    params(("node" = u64, Path)),
    request_body = NodeInput,
    responses((status = 200, body = UpdatedNode), (status = 404), (status = 422))
)]
pub async fn update(mut node: Node, Valid(mut input): Valid<NodeInput>) -> laravel::Result<Json<UpdatedNode>> {
    input.check_fqdn()?;
    let mut previous = node.clone();
    update!(node { ..input }).await?;

    // Wings still listens where it did before, but the new FQDN may be the fix for a wrong one.
    previous.fqdn.clone_from(&node.fqdn);

    Ok(Json(push_configuration(&previous, node).await?))
}

/// Delete a node.
#[utoipa::path(
    delete,
    path = "/api/v1/admin/nodes/{node}", operation_id = "deleteNode",
    tag = "admin",
    params(("node" = u64, Path)),
    responses((status = 204), (status = 404), (status = 409, description = "Servers are on the node"))
)]
pub async fn destroy(node: Node) -> laravel::Result<NoContent> {
    if Server::query().filter(Server::node_id.eq(node.id)).exists().await? {
        return Err(laravel::abort_with(409, "Move or delete this node's servers first."));
    }
    Node::query().filter(Node::id.eq(node.id)).delete().await?;

    Ok(NoContent)
}

async fn find(id: u64) -> laravel::Result<NodeResource> {
    let node = Node::query()
        .filter(Node::id.eq(id))
        .with(Node::location)
        .first_or_fail()
        .await?;

    Ok(NodeResource::from(node))
}

/// Sends `node`'s new settings to Wings, reached the way it was configured before the change.
async fn push_configuration(previous: &Node, node: Node) -> laravel::Result<UpdatedNode> {
    let configuration = node.configuration(&laravel::config().app.url).await?;
    let wings_updated = match wings::update_configuration(previous, &configuration).await {
        Ok(()) => true,
        Err(error) => {
            tracing::warn!(node = node.id, %error, "couldn't send the new configuration to Wings");
            false
        }
    };

    Ok(UpdatedNode {
        node: find(node.id).await?,
        wings_updated,
    })
}
