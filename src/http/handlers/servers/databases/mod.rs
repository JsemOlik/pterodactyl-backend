//! MySQL databases for a server, each with its own user, on the panel's database hosts.

pub mod password;

use laravel::config::Section;
use laravel::db;
use laravel::http::NoContent;
use laravel::prelude::*;
use laravel::time::Timestamp;
use laravel::validation::{ValidRequest, invalid};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::config::databases::Databases;
use crate::databases;
use crate::http::server_access::{ClientServer, ServerAccess};
use crate::models::{Database, DatabaseHost, Server};
use crate::permissions::Permission;

#[derive(Serialize, ToSchema)]
#[schema(as = ServerDatabase)]
pub struct DatabaseResource {
    pub id: u64,
    /// Its name on the host.
    pub name: String,
    pub username: String,
    /// Where the user may connect from: `%` for anywhere, an address, or a pattern like `10.0.0.%`.
    pub remote: String,
    /// Connections the user may hold at once; none means no limit.
    pub max_connections: Option<i32>,
    pub host: DatabaseAddress,
    /// Only for users who may see it.
    pub password: Option<String>,
    #[schema(value_type = String, format = DateTime)]
    pub created_at: Timestamp,
}

/// Where to connect.
#[derive(Serialize, ToSchema)]
pub struct DatabaseAddress {
    pub address: String,
    pub port: i32,
}

impl DatabaseResource {
    pub fn new(database: &Database, host: &DatabaseHost, access: &ServerAccess) -> Self {
        Self {
            id: database.id,
            name: database.database.clone(),
            username: database.username.clone(),
            remote: database.remote.clone(),
            max_connections: database.max_connections,
            host: DatabaseAddress {
                address: host.host.clone(),
                port: host.port,
            },
            password: access
                .can(Permission::DatabaseViewPassword)
                .then(|| database.password.to_string()),
            created_at: database.created_at,
        }
    }
}

/// The server's databases.
#[utoipa::path(
    get,
    path = "/api/v1/servers/{server}/databases", operation_id = "listMyServerDatabases",
    tag = "databases",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    responses((status = 200, body = Vec<DatabaseResource>), (status = 403), (status = 404), (status = 409))
)]
pub async fn index(access: ClientServer) -> laravel::Result<Json<Vec<DatabaseResource>>> {
    access.authorize(Permission::DatabaseRead)?;

    let databases = Database::query()
        .filter(Database::server_id.eq(access.server.id))
        .with(Database::database_host)
        .order_by(Database::id)
        .get()
        .await?;

    Ok(Json(
        databases
            .iter()
            .map(|database| DatabaseResource::new(database, &database.database_host, &access))
            .collect(),
    ))
}

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct DatabaseInput {
    /// Letters, digits, dashes and underscores. The host's name for it starts with the server's prefix, like
    /// `s12_`.
    #[validate(required, min_length(3), max_length(48))]
    database: String,
    /// Where the user may connect from: `%` for anywhere (the default), an address, or a pattern like `10.0.0.%`.
    #[validate(max_length(191))]
    remote: Option<String>,
}

/// Make a database. It goes on a host for the server's node, or any host when the node has none.
#[utoipa::path(
    post,
    path = "/api/v1/servers/{server}/databases", operation_id = "createMyServerDatabase",
    tag = "databases",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    request_body = DatabaseInput,
    responses(
        (status = 201, body = DatabaseResource),
        (status = 403),
        (status = 404),
        (status = 409, description = "The server has as many databases as it can"),
        (status = 422),
        (status = 429),
        (status = 502, description = "The database host couldn't make it"),
        (status = 503, description = "There's no database host for this server")
    )
)]
pub async fn store(
    access: ClientServer,
    config: Section<Databases>,
    input: ValidRequest<DatabaseInput>,
) -> laravel::Result<(StatusCode, Json<DatabaseResource>)> {
    access.authorize(Permission::DatabaseCreate)?;
    if !config.enabled {
        return Err(laravel::abort_with(403, "Databases are turned off on this panel."));
    }
    let requested = input.database.trim();
    if !databases::is_valid_name(requested) {
        invalid!(database => "Use only letters, numbers, dashes and underscores.");
    }
    let remote = input
        .remote
        .as_deref()
        .map(str::trim)
        .filter(|r| !r.is_empty())
        .unwrap_or("%");
    if !databases::is_valid_remote(remote) {
        invalid!(remote => "Enter %, an IP address, or a pattern like 10.0.0.%.");
    }
    let server = &access.server;
    let name = databases::database_name(server, requested);
    let taken = Database::query()
        .filter(Database::server_id.eq(server.id) & Database::database.eq(&name))
        .exists()
        .await?;
    if taken {
        invalid!(database => "This server already has a database with that name.");
    }

    let (database, host) = db::transaction(async |_| {
        // One request at a time per server, so two can't both take the last place.
        Server::query()
            .filter(Server::id.eq(server.id))
            .lock_for_update()
            .first()
            .await?;
        let count = Database::query()
            .filter(Database::server_id.eq(server.id))
            .count()
            .await?;
        if count >= u64::try_from(server.database_limit).unwrap_or(0) {
            return Err(laravel::abort_with(
                409,
                "This server has as many databases as it can have.",
            ));
        }
        let host = pick_host(server, config.allow_random).await?;
        let (database, _) = databases::create(server, &host, name.clone(), remote.to_owned())
            .await
            .map_err(|error| databases::error(&host, error))?;

        Ok((database, host))
    })
    .await?;

    access
        .activity("server:database.create", input.request())
        .subject(&database)
        .property("name", &database.database)
        .log()
        .await?;

    Ok((
        StatusCode::CREATED,
        Json(DatabaseResource::new(&database, &host, &access)),
    ))
}

/// Delete a database and its user from the host.
#[utoipa::path(
    delete,
    path = "/api/v1/servers/{server}/databases/{database}", operation_id = "deleteMyServerDatabase",
    tag = "databases",
    params(
        ("server" = String, Path, description = "The server's UUID or short id"),
        ("database" = u64, Path, description = "The database's id"),
    ),
    responses((status = 204), (status = 403), (status = 404), (status = 409), (status = 502))
)]
pub async fn destroy(
    access: ClientServer,
    Params(params): Params<DatabaseParams>,
    request: Request,
) -> laravel::Result<NoContent> {
    access.authorize(Permission::DatabaseDelete)?;
    let database = find(&access, &params).await?;
    let host = DatabaseHost::find_or_fail(database.database_host_id).await?;
    let name = database.database.clone();
    let id = database.id;
    databases::delete(database)
        .await
        .map_err(|error| databases::error(&host, error))?;

    access
        .activity("server:database.delete", &request)
        .property("name", name)
        .property("id", id)
        .log()
        .await?;

    Ok(NoContent)
}

/// A host on the server's node, or when it has none and `allow_random` is on, any host. Picked at random, as in
/// PHP, so databases spread over the hosts.
async fn pick_host(server: &Server, allow_random: bool) -> laravel::Result<DatabaseHost> {
    let on_node = DatabaseHost::query()
        .filter(DatabaseHost::node_id.eq(server.node_id))
        .order_by(db::random())
        .first()
        .await?;
    let host = match on_node {
        Some(host) => Some(host),
        None if allow_random => DatabaseHost::query().order_by(db::random()).first().await?,
        None => None,
    };

    host.ok_or_else(|| laravel::abort_with(503, "There's no database host for this server's node."))
}

#[derive(Deserialize)]
pub struct DatabaseParams {
    database: String,
}

/// The server's database the route names.
async fn find(access: &ServerAccess, params: &DatabaseParams) -> laravel::Result<Database> {
    let id = params.database.parse::<u64>().map_err(|_| laravel::abort(404))?;

    Database::first_where(Database::server_id.eq(access.server.id) & Database::id.eq(id))
        .await?
        .ok_or_else(|| laravel::abort(404))
}
