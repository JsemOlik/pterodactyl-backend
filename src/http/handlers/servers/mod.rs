//! The servers a user can see, and what they can do with them.

use std::collections::{HashMap, HashSet};
use std::net::IpAddr;

use laravel::model::update;
use laravel::pagination::Paginator;
use laravel::prelude::*;
use laravel::str::Uuid;
use laravel::validation::ValidRequest;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::http::server_access::{ClientServer, ServerAccess};
use crate::models::{AdminAccess, Egg, EggIcon, EggKind, Node, Server, ServerStatus, ServerTransfer, Subuser, User};
use crate::openapi::Page;
use crate::permissions::Permission;
use crate::workloads::{Capability, DatabaseEngine};

pub mod activity;
pub mod addons;
pub mod allocations;
pub mod backups;
pub mod command;
pub mod connection;
pub mod crash;
pub mod databases;
pub mod files;
pub mod icon;
pub mod image;
pub mod invites;
pub mod modpacks;
pub mod performance;
pub mod players;
pub mod power;
pub mod reinstall;
pub mod resources;
pub mod schedules;
pub mod startup;
pub mod stats;
pub mod subusers;
pub mod updates;
pub mod websocket;
pub mod worlds;

#[derive(Serialize, ToSchema)]
pub struct Limits {
    /// MiB; 0 is unlimited.
    pub memory: u64,
    /// MiB; -1 is unlimited.
    pub swap: i64,
    /// MiB; 0 is unlimited.
    pub disk: u64,
    pub io: i32,
    /// Percent of one thread; 0 is unlimited.
    pub cpu: i32,
    pub threads: Option<String>,
    pub oom_disabled: bool,
}

#[derive(Serialize, ToSchema)]
pub struct FeatureLimits {
    pub databases: i32,
    pub allocations: i32,
    pub backups: i32,
}

#[derive(Serialize, ToSchema)]
pub struct Sftp {
    pub host: String,
    pub port: i32,
}

#[derive(Serialize, ToSchema)]
pub struct PrimaryAllocation {
    #[schema(value_type = String)]
    pub ip: IpAddr,
    pub ip_alias: Option<String>,
    pub port: i32,
}

/// A server, as its owner (or a root admin) sees it.
#[derive(Serialize, ToSchema)]
#[schema(as = MyServer)]
pub struct ServerResource {
    pub kind: EggKind,
    pub engine: Option<DatabaseEngine>,
    pub capabilities: Vec<Capability>,
    #[schema(value_type = String, format = Uuid)]
    pub uuid: Uuid,
    /// The first eight characters of the UUID. Either one works in URLs.
    pub short_id: String,
    pub name: String,
    pub description: String,
    /// Where to load the server's icon from, if it has one. The URL changes whenever the icon does.
    pub icon: Option<String>,
    /// Empty when the server is installed and usable.
    pub status: Option<ServerStatus>,
    pub is_owner: bool,
    pub node: String,
    pub is_node_under_maintenance: bool,
    /// Moving to another node. Only root admins can use it meanwhile, to watch.
    pub is_transferring: bool,
    pub sftp: Sftp,
    pub allocation: PrimaryAllocation,
    pub limits: Limits,
    pub feature_limits: FeatureLimits,
    /// The default icon for the server's egg, shown when the server has no icon of its own.
    pub egg_icon: Option<EggIcon>,
    /// The egg's features, like `eula` or `java_version`, which turn on helpers in the console.
    pub egg_features: Vec<String>,
    pub image: String,
    /// What the user may do here. `*` is everything.
    pub permissions: Vec<String>,
}

impl ServerResource {
    pub(crate) fn new(access: &ServerAccess, server: &Server) -> Self {
        let node = &access.node;
        Self {
            kind: server.egg.kind,
            capabilities: server.capabilities(),
            engine: server.egg.engine().map(|e| e.engine),
            uuid: server.uuid,
            short_id: server.short_id.clone(),
            name: server.name.clone(),
            description: server.description.clone(),
            icon: server
                .icon
                .as_ref()
                .map(|icon| format!("/api/v1/servers/{}/icon/{icon}", server.uuid)),
            status: server.status,
            is_owner: access.is_owner(),
            node: node.name.clone(),
            is_node_under_maintenance: node.maintenance_mode,
            is_transferring: access.transferring,
            sftp: Sftp {
                host: node.fqdn.clone(),
                port: node.daemon_sftp,
            },
            allocation: PrimaryAllocation {
                ip: server.allocation.ip,
                ip_alias: server.allocation.ip_alias.clone(),
                port: server.allocation.port,
            },
            limits: Limits {
                memory: server.memory,
                swap: server.swap,
                disk: server.disk,
                io: server.io,
                cpu: server.cpu,
                threads: server.threads.clone(),
                oom_disabled: server.oom_disabled,
            },
            feature_limits: FeatureLimits {
                databases: server.database_limit,
                allocations: server.allocation_limit,
                backups: server.backup_limit,
            },
            egg_icon: server.egg.display_icon(),
            egg_features: server.egg.features.0.clone(),
            image: server.image.clone(),
            permissions: access.permissions(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Enum, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ServerScope {
    /// The user's own servers.
    #[default]
    Mine,
    /// Every server on the panel, for admins who may open every server. Others get their own.
    All,
}

#[laravel::query]
pub struct ServerFilters {
    /// Matches the name, or the UUID or short id exactly.
    search: Option<String>,
    #[default]
    scope: ServerScope,
    #[default = 50]
    #[validate(min_value(1), max_value(100))]
    per_page: u64,
}

/// A user looking at many servers at once, with what's needed to tell their access to each.
pub(crate) struct Viewer {
    pub user: User,
    staff: bool,
    /// What the user was given on servers they don't own.
    shared: HashMap<u64, Vec<Permission>>,
    transferring: HashSet<u64>,
}

impl Viewer {
    pub async fn of(user: User) -> laravel::Result<Self> {
        let staff = AdminAccess::of(&user).await?.access_servers();
        let shared = Subuser::query()
            .filter(Subuser::user_id.eq(user.id))
            .get()
            .await?
            .into_iter()
            .map(|subuser| (subuser.server_id, subuser.permissions.0))
            .collect();
        // Few servers are ever moving at once, so one query covers them.
        let transferring = ServerTransfer::query()
            .filter(ServerTransfer::successful.is_null())
            .pluck(ServerTransfer::server_id)
            .await?
            .into_iter()
            .collect();

        Ok(Self {
            user,
            staff,
            shared,
            transferring,
        })
    }

    /// The user's access to a server they own, share, or see as staff. Its node has to be loaded.
    pub fn access(&self, server: Server) -> ServerAccess {
        let full_access = server.owner_id == self.user.id || self.staff;
        ServerAccess {
            node: Node::clone(&server.node),
            user: self.user.clone(),
            staff: self.staff,
            subuser_permissions: (!full_access).then(|| self.shared.get(&server.id).cloned().unwrap_or_default()),
            transferring: self.transferring.contains(&server.id),
            server,
        }
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/servers", operation_id = "listMyServers",
    tag = "servers",
    params(
        ("search" = Option<String>, Query, description = "Matches the name, or the UUID or short id exactly"),
        ("scope" = inline(Option<ServerScope>), Query, description = "`mine` (default), or `all` for root admins"),
        ("page" = Option<u64>, Query),
        ("per_page" = Option<u64>, Query, description = "1 to 100 (default 50)"),
    ),
    responses((status = 200, body = Page<ServerResource>))
)]
pub async fn index(
    Authenticated(user): Authenticated<User>,
    Query(filters): Query<ServerFilters>,
) -> laravel::Result<Json<Paginator<ServerResource>>> {
    let search = filters
        .search
        .as_deref()
        .map(str::trim)
        .filter(|search| !search.is_empty());
    let viewer = Viewer::of(user).await?;
    let user_id = viewer.user.id;
    let everything = filters.scope == ServerScope::All && viewer.staff;

    let servers = Server::query()
        .when(!everything, |query| {
            query.filter(Server::owner_id.eq(user_id) | Server::subusers.exists_where(Subuser::user_id.eq(user_id)))
        })
        .when_some(search, |query, search| {
            let exact = search.parse::<Uuid>().map_or_else(
                |_| Server::short_id.eq(search.to_lowercase()),
                |uuid| Server::uuid.eq(uuid),
            );
            query.filter(Server::name.contains(search) | exact)
        })
        .with((Server::node, Server::egg, Server::allocation))
        .order_by(Server::name)
        .order_by(Server::id)
        .paginate(filters.per_page)
        .await?
        .map(|server| {
            let access = viewer.access(server);
            ServerResource::new(&access, &access.server)
        });

    Ok(Json(servers))
}

#[utoipa::path(
    get,
    path = "/api/v1/servers/{server}", operation_id = "getMyServer",
    tag = "servers",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    responses((status = 200, body = ServerResource), (status = 404))
)]
pub async fn show(access: ServerAccess) -> laravel::Result<Json<ServerResource>> {
    Ok(Json(resource(&access).await?))
}

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct Rename {
    #[validate(required, max_length(191))]
    name: String,
    /// Left as it is when not sent.
    #[validate(max_length(2000))]
    description: Option<String>,
}

/// Rename the server, or change its description.
#[utoipa::path(
    patch,
    path = "/api/v1/servers/{server}", operation_id = "renameMyServer",
    tag = "servers",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    request_body = Rename,
    responses((status = 200, body = ServerResource), (status = 403), (status = 404), (status = 409), (status = 422))
)]
pub async fn update(mut access: ClientServer, input: ValidRequest<Rename>) -> laravel::Result<Json<ServerResource>> {
    access.authorize(crate::permissions::Permission::SettingsRename)?;
    let (name, description) = (input.name.trim().to_owned(), input.description.clone());
    let old_name = access.server.name.clone();

    let server = &mut access.0.server;
    update!(server {
        name: &name,
        description: description.unwrap_or_else(|| server.description.clone()),
    })
    .await?;

    if old_name != name {
        access
            .activity("server:settings.rename", input.request())
            .property("old", old_name)
            .property("new", &name)
            .log()
            .await?;
    }

    Ok(Json(resource(&access).await?))
}

/// The server as [`ServerResource`], fresh from the database.
pub async fn resource(access: &ServerAccess) -> laravel::Result<ServerResource> {
    let server = Server::query()
        .filter(Server::id.eq(access.server.id))
        .with((Server::egg, Server::allocation))
        .first_or_fail()
        .await?;

    Ok(ServerResource::new(access, &server))
}

/// The server with its egg's variables and its own values, for resolving the environment.
pub async fn with_variables(id: u64) -> laravel::Result<Server> {
    Server::query()
        .filter(Server::id.eq(id))
        .with((Server::egg.with(Egg::variables), Server::variables, Server::allocation))
        .first_or_fail()
        .await
}
