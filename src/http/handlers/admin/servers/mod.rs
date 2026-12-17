use std::collections::HashMap;
use std::net::IpAddr;

use laravel::db;
use laravel::http::NoContent;
use laravel::model::{create, update};
use laravel::pagination::Paginator;
use laravel::prelude::*;
use laravel::str::Uuid;
use laravel::time::Timestamp;
use laravel::validation::invalid;
use serde::Serialize;
use utoipa::ToSchema;

use crate::databases;
use crate::models::{
    Allocation, Database, Egg, Location, Node, Server, ServerStatus, ServerTransfer, ServerVariable, User,
};
use crate::openapi::Page;
use crate::variable_rules::resolve_environment;
use crate::wings;

pub mod build;
pub mod reinstall;
pub mod startup;
pub mod suspension;
pub mod transfer;

#[derive(Serialize, ToSchema)]
pub struct ServerOwner {
    pub id: u64,
    pub username: String,
    pub email: String,
}

#[derive(Serialize, ToSchema)]
pub struct ServerNode {
    pub id: u64,
    pub name: String,
}

#[derive(Serialize, ToSchema)]
pub struct ServerEgg {
    pub id: u64,
    pub name: String,
}

#[derive(Serialize, ToSchema)]
pub struct ServerAllocation {
    pub id: u64,
    #[schema(value_type = String)]
    pub ip: IpAddr,
    pub ip_alias: Option<String>,
    pub port: i32,
    /// The allocation players connect to.
    pub primary: bool,
}

/// A server as it's listed.
#[derive(Serialize, ToSchema)]
pub struct ServerSummary {
    pub id: u64,
    #[schema(value_type = String, format = Uuid)]
    pub uuid: Uuid,
    pub short_id: String,
    pub name: String,
    /// Empty when the server is installed and usable.
    pub status: Option<ServerStatus>,
    pub owner: ServerOwner,
    pub node: ServerNode,
    pub egg: ServerEgg,
    pub allocation: ServerAllocation,
    /// MiB; 0 is unlimited.
    pub memory: u64,
    /// MiB; 0 is unlimited.
    pub disk: u64,
    /// Percent of one thread; 0 is unlimited.
    pub cpu: i32,
    #[schema(value_type = String, format = DateTime)]
    pub created_at: Timestamp,
}

impl From<Server> for ServerSummary {
    fn from(server: Server) -> Self {
        Self {
            owner: owner(&server),
            node: ServerNode {
                id: server.node.id,
                name: server.node.name.clone(),
            },
            egg: ServerEgg {
                id: server.egg.id,
                name: server.egg.name.clone(),
            },
            allocation: allocation(&server.allocation, true),
            id: server.id,
            uuid: server.uuid,
            short_id: server.short_id,
            name: server.name,
            status: server.status,
            memory: server.memory,
            disk: server.disk,
            cpu: server.cpu,
            created_at: server.created_at,
        }
    }
}

/// One of the egg's variables, with the server's value.
#[derive(Serialize, ToSchema)]
pub struct ServerVariableResource {
    pub id: u64,
    pub name: String,
    pub description: String,
    pub env_variable: String,
    pub default_value: String,
    pub value: String,
    pub rules: String,
    pub user_viewable: bool,
    pub user_editable: bool,
}

#[derive(Serialize, ToSchema)]
pub struct ServerMount {
    pub id: u64,
    pub name: String,
    pub source: String,
    pub target: String,
    pub read_only: bool,
}

/// A move to another node that's still going.
#[derive(Serialize, ToSchema)]
pub struct ServerTransferResource {
    pub id: u64,
    pub old_node: ServerNode,
    pub new_node: ServerNode,
    #[schema(value_type = String, format = DateTime)]
    pub started_at: Timestamp,
}

/// A server with everything an admin can change.
#[derive(Serialize, ToSchema)]
pub struct ServerResource {
    pub id: u64,
    #[schema(value_type = String, format = Uuid)]
    pub uuid: Uuid,
    pub short_id: String,
    pub external_id: Option<String>,
    pub name: String,
    pub description: String,
    pub status: Option<ServerStatus>,
    pub owner: ServerOwner,
    pub node: ServerNode,
    pub egg: ServerEgg,
    /// Every allocation, the primary one first.
    pub allocations: Vec<ServerAllocation>,
    pub variables: Vec<ServerVariableResource>,
    pub mounts: Vec<ServerMount>,
    /// MiB; 0 is unlimited.
    pub memory: u64,
    /// MiB; -1 is unlimited.
    pub swap: i64,
    /// MiB; 0 is unlimited.
    pub disk: u64,
    /// Block IO weight, 10 to 1000.
    pub io: i32,
    /// Percent of one thread; 0 is unlimited.
    pub cpu: i32,
    /// The CPU threads it may use, like `0-1,3`. Empty for any.
    pub threads: Option<String>,
    pub oom_disabled: bool,
    pub startup: String,
    pub image: String,
    pub skip_scripts: bool,
    pub allocation_limit: i32,
    pub database_limit: i32,
    pub backup_limit: i32,
    /// The move to another node that's going, if there is one.
    pub transfer: Option<ServerTransferResource>,
    #[schema(value_type = Option<String>, format = DateTime)]
    pub installed_at: Option<Timestamp>,
    #[schema(value_type = String, format = DateTime)]
    pub created_at: Timestamp,
    #[schema(value_type = String, format = DateTime)]
    pub updated_at: Timestamp,
}

impl From<Server> for ServerResource {
    fn from(server: Server) -> Self {
        let variables = wings::server::server_variables(&server)
            .into_iter()
            .map(|(variable, value)| ServerVariableResource {
                id: variable.id,
                name: variable.name.clone(),
                description: variable.description.clone(),
                env_variable: variable.env_variable.clone(),
                default_value: variable.default_value.clone(),
                value,
                rules: variable.rules.clone(),
                user_viewable: variable.user_viewable,
                user_editable: variable.user_editable,
            })
            .collect();

        let mut allocations: Vec<ServerAllocation> = server
            .allocations
            .iter()
            .map(|item| allocation(item, item.id == server.allocation_id))
            .collect();
        allocations.sort_by_key(|item| (!item.primary, item.ip, item.port));

        Self {
            owner: owner(&server),
            node: ServerNode {
                id: server.node.id,
                name: server.node.name.clone(),
            },
            egg: ServerEgg {
                id: server.egg.id,
                name: server.egg.name.clone(),
            },
            allocations,
            variables,
            mounts: server
                .mounts
                .iter()
                .map(|mount| ServerMount {
                    id: mount.id,
                    name: mount.name.clone(),
                    source: mount.source.clone(),
                    target: mount.target.clone(),
                    read_only: mount.read_only,
                })
                .collect(),
            id: server.id,
            uuid: server.uuid,
            short_id: server.short_id,
            external_id: server.external_id,
            name: server.name,
            description: server.description,
            status: server.status,
            memory: server.memory,
            swap: server.swap,
            disk: server.disk,
            io: server.io,
            cpu: server.cpu,
            threads: server.threads,
            oom_disabled: server.oom_disabled,
            startup: server.startup,
            image: server.image,
            skip_scripts: server.skip_scripts,
            allocation_limit: server.allocation_limit,
            database_limit: server.database_limit,
            backup_limit: server.backup_limit,
            transfer: None,
            installed_at: server.installed_at,
            created_at: server.created_at,
            updated_at: server.updated_at,
        }
    }
}

fn owner(server: &Server) -> ServerOwner {
    ServerOwner {
        id: server.owner.id,
        username: server.owner.username.clone(),
        email: server.owner.email.clone(),
    }
}

fn allocation(allocation: &Allocation, primary: bool) -> ServerAllocation {
    ServerAllocation {
        id: allocation.id,
        ip: allocation.ip,
        ip_alias: allocation.ip_alias.clone(),
        port: allocation.port,
        primary,
    }
}

#[laravel::query]
pub struct ServerFilters {
    /// Matches the name, or the short id exactly.
    search: Option<String>,
    node_id: Option<u64>,
    owner_id: Option<u64>,
    egg_id: Option<u64>,
    #[default = 50]
    #[validate(min_value(1), max_value(100))]
    per_page: u64,
}

#[utoipa::path(
    get,
    path = "/api/v1/admin/servers", operation_id = "listServers",
    tag = "admin",
    params(
        ("search" = Option<String>, Query, description = "Matches the name, or the short id exactly"),
        ("node_id" = Option<u64>, Query),
        ("owner_id" = Option<u64>, Query),
        ("egg_id" = Option<u64>, Query),
        ("page" = Option<u64>, Query, description = "Page number, from 1"),
        ("per_page" = Option<u64>, Query, description = "Servers per page, 1 to 100 (default 50)"),
    ),
    responses((status = 200, body = Page<ServerSummary>))
)]
pub async fn index(Query(filters): Query<ServerFilters>) -> laravel::Result<Json<Paginator<ServerSummary>>> {
    let search = filters
        .search
        .as_deref()
        .map(str::trim)
        .filter(|search| !search.is_empty());

    let servers = Server::query()
        .when_some(search, |query, search| {
            query.filter(Server::name.contains(search) | Server::short_id.eq(search.to_lowercase()))
        })
        .when_some(filters.node_id, |query, id| query.filter(Server::node_id.eq(id)))
        .when_some(filters.owner_id, |query, id| query.filter(Server::owner_id.eq(id)))
        .when_some(filters.egg_id, |query, id| query.filter(Server::egg_id.eq(id)))
        .with((Server::owner, Server::node, Server::egg, Server::allocation))
        .order_by(Server::name)
        .order_by(Server::id)
        .paginate(filters.per_page)
        .await?
        .map(ServerSummary::from);

    Ok(Json(servers))
}

#[utoipa::path(
    get,
    path = "/api/v1/admin/servers/{server}", operation_id = "getServer",
    tag = "admin",
    params(("server" = u64, Path)),
    responses((status = 200, body = ServerResource), (status = 404))
)]
pub async fn show(server: Server) -> laravel::Result<Json<ServerResource>> {
    Ok(Json(find(server.id).await?))
}

/// Where automatic deployment may put the server.
#[laravel::input]
#[derive(ToSchema)]
pub struct Deployment {
    /// Any node in these locations with room for the server. Empty for any location.
    #[serde(default)]
    #[validate(max_items(100), each(exists(Location::id)))]
    location_ids: Vec<u64>,
}

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct StoreServer {
    #[validate(required, max_length(191))]
    name: String,
    #[validate(max_length(2000))]
    description: Option<String>,
    /// An id from another system, like a billing panel.
    #[validate(max_length(191), unique(Server::external_id))]
    external_id: Option<String>,
    #[validate(required, exists(User::id))]
    owner_id: u64,
    #[validate(required, exists(Egg::id))]
    egg_id: u64,
    /// The Docker image; defaults to the egg's first.
    #[validate(max_length(191), regex(r"\A~?[\w.\-/:@ ]+\z"))]
    image: Option<String>,
    /// The startup command; defaults to the egg's.
    #[validate(max_length(10000))]
    startup: Option<String>,
    /// Values for the egg's variables, by environment variable name. Missing ones take the default.
    #[serde(default)]
    environment: HashMap<String, String>,
    /// Skip the egg's install script.
    #[serde(default)]
    skip_scripts: bool,
    /// Defaults to true: the server isn't killed when it runs out of memory.
    oom_disabled: Option<bool>,
    /// MiB; 0 is unlimited.
    #[validate(required)]
    memory: u64,
    /// MiB; -1 is unlimited. Defaults to 0.
    #[validate(min_value(-1))]
    swap: Option<i64>,
    /// MiB; 0 is unlimited.
    #[validate(required)]
    disk: u64,
    /// Block IO weight, 10 to 1000. Defaults to 500.
    #[validate(min_value(10), max_value(1000))]
    io: Option<i32>,
    /// Percent of one thread; 0 is unlimited. Defaults to 0.
    #[validate(min_value(0))]
    cpu: Option<i32>,
    /// The CPU threads it may use, like `0-1,3`.
    #[validate(max_length(191), regex(r"\A[0-9,\-]+\z"))]
    threads: Option<String>,
    #[validate(min_value(0))]
    allocation_limit: Option<i32>,
    #[validate(min_value(0))]
    database_limit: Option<i32>,
    #[validate(min_value(0))]
    backup_limit: Option<i32>,
    /// The primary allocation. Leave it out and send `deployment` to pick one automatically.
    #[validate(required_without(deployment), exists(Allocation::id))]
    allocation_id: Option<u64>,
    /// More allocations on the same node.
    #[serde(default)]
    #[validate(max_items(100), each(exists(Allocation::id)))]
    additional_allocation_ids: Vec<u64>,
    deployment: Option<Deployment>,
    /// Start the server once it's installed.
    #[serde(default)]
    start_on_completion: bool,
}

/// Create a server, then have Wings install it. When Wings can't be reached, nothing is created.
#[utoipa::path(
    post,
    path = "/api/v1/admin/servers", operation_id = "createServer",
    tag = "admin",
    request_body = StoreServer,
    responses(
        (status = 201, body = ServerResource),
        (status = 422, description = "Invalid input, or no node or allocation has room"),
        (status = 502, description = "Wings couldn't be reached")
    )
)]
pub async fn store(Valid(input): Valid<StoreServer>) -> laravel::Result<(StatusCode, Json<ServerResource>)> {
    let egg = Egg::query()
        .filter(Egg::id.eq(input.egg_id))
        .with(Egg::variables)
        .first_or_fail()
        .await?;

    let image = match input.image.clone().filter(|image| !image.trim().is_empty()) {
        Some(image) => image,
        None => match egg.docker_images.0.first() {
            Some(image) => image.image.clone(),
            None => invalid!(image => "The egg has no Docker images, so pick one."),
        },
    };
    let mut variables = egg.variables.to_vec();
    variables.sort_by_key(|variable| (variable.sort_order, variable.id));
    let values = resolve_environment(
        &variables,
        &input.environment,
        |variable| variable.default_value.clone(),
        |_| true,
    )?;
    let (primary, additional) = allocations_for(&input).await?;

    let (uuid, short_id) = Server::new_identity();
    let server = db::transaction(async |_| {
        let server = create!(Server {
            uuid,
            short_id: &short_id,
            external_id: input.external_id.clone().filter(|id| !id.trim().is_empty()),
            node_id: primary.node_id,
            owner_id: input.owner_id,
            egg_id: egg.id,
            allocation_id: primary.id,
            name: input.name.trim(),
            description: input.description.clone().unwrap_or_default(),
            status: Some(ServerStatus::Installing),
            skip_scripts: input.skip_scripts,
            memory: input.memory,
            swap: input.swap.unwrap_or(0),
            disk: input.disk,
            io: input.io.unwrap_or(500),
            cpu: input.cpu.unwrap_or(0),
            threads: input.threads.clone().filter(|threads| !threads.is_empty()),
            oom_disabled: input.oom_disabled.unwrap_or(true),
            startup: input
                .startup
                .clone()
                .filter(|startup| !startup.trim().is_empty())
                .unwrap_or_else(|| egg.startup.clone()),
            image: &image,
            allocation_limit: input.allocation_limit.unwrap_or(0),
            database_limit: input.database_limit.unwrap_or(0),
            backup_limit: input.backup_limit.unwrap_or(0),
        })
        .await?;

        let ids: Vec<u64> = std::iter::once(primary.id)
            .chain(additional.iter().map(|a| a.id))
            .collect();
        let claimed = Allocation::query()
            .filter(Allocation::id.is_in(ids.clone()) & Allocation::server_id.is_null())
            .update()
            .server_id(Some(server.id))
            .await?;
        if claimed != ids.len() as u64 {
            invalid!(allocation_id => "Another server just took one of these allocations. Pick again.");
        }

        save_variables(server.id, &values).await?;

        Ok(server)
    })
    .await?;

    let node = Node::find_or_fail(server.node_id).await?;
    if let Err(error) = wings::create_server(&node, &server, input.start_on_completion).await {
        tracing::warn!(server = server.id, %error, "Wings couldn't create the server");
        Server::query().filter(Server::id.eq(server.id)).delete().await?;
        return Err(laravel::abort_with(
            502,
            format!("Couldn't reach Wings on {}, so the server wasn't created.", node.name),
        ));
    }

    Ok((StatusCode::CREATED, Json(find(server.id).await?)))
}

/// Replaces the server's variable values.
async fn save_variables(server_id: u64, values: &[(u64, String)]) -> laravel::Result<()> {
    ServerVariable::query()
        .filter(ServerVariable::server_id.eq(server_id))
        .delete()
        .await?;
    for (variable_id, value) in values {
        create!(ServerVariable {
            server_id,
            variable_id: *variable_id,
            value,
        })
        .await?;
    }

    Ok(())
}

/// The primary allocation and any additional ones, which must be free and on the same node.
async fn allocations_for(input: &StoreServer) -> laravel::Result<(Allocation, Vec<Allocation>)> {
    let primary = match (input.allocation_id, &input.deployment) {
        (Some(id), _) => {
            let allocation = Allocation::find_or_fail(id).await?;
            if allocation.server_id.is_some() {
                invalid!(allocation_id => "Another server uses this allocation.");
            }
            allocation
        }
        (None, Some(deployment)) => deploy(input.memory, input.disk, &deployment.location_ids).await?,
        (None, None) => invalid!(allocation_id => "Pick an allocation, or let the panel deploy the server."),
    };

    let additional = free_allocations(
        "additional_allocation_ids",
        &input.additional_allocation_ids,
        primary.node_id,
        &[primary.id],
    )
    .await?;

    Ok((primary, additional))
}

/// The allocations `ids` names, which must be free and on `node_id`. Ids in `skip` are left out.
async fn free_allocations(field: &str, ids: &[u64], node_id: u64, skip: &[u64]) -> laravel::Result<Vec<Allocation>> {
    let mut allocations = Vec::new();
    for (index, id) in ids.iter().enumerate() {
        if skip.contains(id) || allocations.iter().any(|a: &Allocation| a.id == *id) {
            continue;
        }
        let allocation = Allocation::find_or_fail(*id).await?;
        if allocation.node_id != node_id {
            invalid!(format!("{field}.{index}") => "This allocation is on another node.");
        }
        if allocation.server_id.is_some() {
            invalid!(format!("{field}.{index}") => "Another server uses this allocation.");
        }
        allocations.push(allocation);
    }

    Ok(allocations)
}

/// A free allocation on a random node with room for the server.
async fn deploy(memory: u64, disk: u64, location_ids: &[u64]) -> laravel::Result<Allocation> {
    let nodes: Vec<u64> = Node::viable(memory, disk, location_ids)
        .await?
        .into_iter()
        .map(|node| node.id)
        .collect();
    if nodes.is_empty() {
        invalid!("deployment.location_ids" => "No public node in these locations has enough memory and disk left.");
    }

    match Allocation::query()
        .filter(Allocation::node_id.is_in(nodes) & Allocation::server_id.is_null())
        .order_by(db::random())
        .first()
        .await?
    {
        Some(allocation) => Ok(allocation),
        None => invalid!("deployment.location_ids" => "The nodes with room have no free allocations."),
    }
}

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct UpdateDetails {
    #[validate(required, max_length(191))]
    name: String,
    #[validate(max_length(2000))]
    description: Option<String>,
    /// An id from another system, like a billing panel.
    #[validate(max_length(191))]
    external_id: Option<String>,
    #[validate(required, exists(User::id))]
    owner_id: u64,
}

/// What Wings knows about a change it was sent.
#[derive(Serialize, ToSchema)]
pub struct UpdatedServer {
    pub server: ServerResource,
    /// `false` when Wings couldn't be reached. The change is saved either way, and Wings picks it up the next
    /// time the server starts.
    pub wings_synced: bool,
}

/// Change a server's name, description, external id, or owner.
#[utoipa::path(
    patch,
    path = "/api/v1/admin/servers/{server}", operation_id = "updateServerDetails",
    tag = "admin",
    params(("server" = u64, Path)),
    request_body = UpdateDetails,
    responses((status = 200, body = UpdatedServer), (status = 404), (status = 422))
)]
pub async fn update(mut server: Server, Valid(input): Valid<UpdateDetails>) -> laravel::Result<Json<UpdatedServer>> {
    let external_id = input.external_id.filter(|id| !id.trim().is_empty());
    if let Some(id) = &external_id
        && Server::query()
            .filter(Server::external_id.eq(id) & Server::id.ne(server.id))
            .exists()
            .await?
    {
        invalid!(external_id => "The external id has already been taken.");
    }

    update!(server {
        name: input.name.trim(),
        description: input.description.unwrap_or_default(),
        external_id,
        owner_id: input.owner_id,
    })
    .await?;

    Ok(Json(synced(server.id).await?))
}

/// Has Wings fetch the server's new configuration, then returns the server.
async fn synced(id: u64) -> laravel::Result<UpdatedServer> {
    let server = Server::find_or_fail(id).await?;
    let node = Node::find_or_fail(server.node_id).await?;
    let wings_synced = match wings::sync_server(&node, &server).await {
        Ok(()) => true,
        Err(error) => {
            tracing::warn!(server = id, %error, "couldn't sync the server with Wings");
            false
        }
    };

    Ok(UpdatedServer {
        server: find(id).await?,
        wings_synced,
    })
}

#[laravel::query]
pub struct DeleteServer {
    /// Delete it from the panel even when Wings can't be reached; its files stay on the node.
    #[default = false]
    force: bool,
}

/// Delete a server and its files on the node.
#[utoipa::path(
    delete,
    path = "/api/v1/admin/servers/{server}", operation_id = "deleteServer",
    tag = "admin",
    params(
        ("server" = u64, Path),
        ("force" = Option<bool>, Query, description = "Delete it even when Wings can't be reached"),
    ),
    responses(
        (status = 204),
        (status = 404),
        (status = 409, description = "The server is moving to another node; cancel that first"),
        (status = 502, description = "Wings couldn't be reached; retry with force")
    )
)]
pub async fn destroy(server: Server, Query(query): Query<DeleteServer>) -> laravel::Result<NoContent> {
    if ServerTransfer::active(server.id).await?.is_some() {
        return Err(laravel::abort_with(
            409,
            "The server is moving to another node. Cancel the move first.",
        ));
    }
    let node = Node::find_or_fail(server.node_id).await?;
    if let Err(error) = wings::delete_server(&node, &server).await {
        tracing::warn!(server = server.id, %error, "Wings couldn't delete the server");
        if !query.force {
            return Err(laravel::abort_with(
                502,
                format!(
                    "Couldn't reach Wings on {}. Delete it anyway to leave its files on the node.",
                    node.name
                ),
            ));
        }
    }

    // Its databases go from their hosts too. The rows go with the server either way.
    let databases = Database::query()
        .filter(Database::server_id.eq(server.id))
        .get()
        .await?;
    for database in databases {
        let name = database.database.clone();
        if let Err(error) = databases::delete(database).await {
            tracing::warn!(server = server.id, database = name, %error, "couldn't delete a server's database");
            if !query.force {
                return Err(laravel::abort_with(
                    502,
                    format!("Couldn't delete the database {name} from its host. Delete it anyway to leave it there."),
                ));
            }
        }
    }

    Server::query().filter(Server::id.eq(server.id)).delete().await?;

    Ok(NoContent)
}

pub async fn find(id: u64) -> laravel::Result<ServerResource> {
    let server = Server::query()
        .filter(Server::id.eq(id))
        .with((
            Server::owner,
            Server::node,
            Server::egg.with(Egg::variables),
            Server::allocation,
            Server::allocations,
            Server::variables,
            Server::mounts,
        ))
        .first_or_fail()
        .await?;
    let transfer = ServerTransfer::query()
        .filter(ServerTransfer::server_id.eq(id) & ServerTransfer::successful.is_null())
        .with((ServerTransfer::old_node, ServerTransfer::new_node))
        .first()
        .await?;

    let mut resource = ServerResource::from(server);
    resource.transfer = transfer.map(|transfer| ServerTransferResource {
        id: transfer.id,
        old_node: ServerNode {
            id: transfer.old_node.id,
            name: transfer.old_node.name.clone(),
        },
        new_node: ServerNode {
            id: transfer.new_node.id,
            name: transfer.new_node.name.clone(),
        },
        started_at: transfer.created_at,
    });

    Ok(resource)
}
