//! MySQL and MariaDB servers the panel makes server databases on.

use laravel::http::NoContent;
use laravel::model::{create, update};
use laravel::prelude::*;
use laravel::time::Timestamp;
use laravel::validation::invalid;
use serde::Serialize;
use utoipa::ToSchema;

use crate::databases::{self, Credentials};
use crate::models::{Database, DatabaseHost, Node, Server};

/// A database host. Its password is never shown.
#[derive(Serialize, ToSchema)]
pub struct DatabaseHostResource {
    pub id: u64,
    pub name: String,
    pub host: String,
    pub port: i32,
    pub username: String,
    /// Servers on this node get their databases here. None makes it a host for any node.
    pub node: Option<HostNode>,
    pub databases_count: u64,
    #[schema(value_type = String, format = DateTime)]
    pub created_at: Timestamp,
    #[schema(value_type = String, format = DateTime)]
    pub updated_at: Timestamp,
}

#[derive(Serialize, ToSchema)]
pub struct HostNode {
    pub id: u64,
    pub name: String,
}

/// A database on a host, and the server it belongs to.
#[derive(Serialize, ToSchema)]
pub struct HostDatabase {
    pub id: u64,
    pub name: String,
    pub username: String,
    pub remote: String,
    pub server: HostServer,
}

#[derive(Serialize, ToSchema)]
pub struct HostServer {
    pub id: u64,
    pub name: String,
    pub short_id: String,
}

/// A database host with its databases.
#[derive(Serialize, ToSchema)]
pub struct DatabaseHostDetails {
    #[serde(flatten)]
    pub host: DatabaseHostResource,
    pub databases: Vec<HostDatabase>,
}

impl DatabaseHostResource {
    fn new(host: &DatabaseHost, node: Option<&Node>, databases_count: u64) -> Self {
        Self {
            id: host.id,
            name: host.name.clone(),
            host: host.host.clone(),
            port: host.port,
            username: host.username.clone(),
            node: node.map(|node| HostNode {
                id: node.id,
                name: node.name.clone(),
            }),
            databases_count,
            created_at: host.created_at,
            updated_at: host.updated_at,
        }
    }
}

/// Every database host.
#[utoipa::path(
    get,
    path = "/api/v1/admin/database-hosts", operation_id = "listDatabaseHosts",
    tag = "admin",
    responses((status = 200, body = Vec<DatabaseHostResource>))
)]
pub async fn index() -> laravel::Result<Json<Vec<DatabaseHostResource>>> {
    let hosts = DatabaseHost::query()
        .with(DatabaseHost::node)
        .with_count(DatabaseHost::databases)
        .order_by(DatabaseHost::name)
        .order_by(DatabaseHost::id)
        .get()
        .await?;

    Ok(Json(
        hosts
            .iter()
            .map(|host| DatabaseHostResource::new(host, host.node.as_ref(), host.databases.count()))
            .collect(),
    ))
}

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct DatabaseHostInput {
    #[validate(required, max_length(191))]
    name: String,
    /// A hostname or IP address the panel can reach.
    #[validate(required, max_length(191))]
    host: String,
    #[validate(required, min_value(1), max_value(65535))]
    port: i32,
    /// An account that may create databases and users, and grant on them.
    #[validate(required, max_length(32))]
    username: String,
    /// Leave it out when changing a host to keep the current one.
    password: Option<String>,
    /// Servers on this node get their databases here. Leave it out for a host any node may use.
    node_id: Option<u64>,
}

impl DatabaseHostInput {
    fn host(&self) -> laravel::Result<String> {
        let host = self.host.trim();
        if !host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        {
            invalid!(host => "Enter a hostname or an IP address.");
        }

        Ok(host.to_owned())
    }

    async fn node_id(&self) -> laravel::Result<Option<u64>> {
        if let Some(id) = self.node_id
            && Node::find(id).await?.is_none()
        {
            invalid!(node_id => "That node doesn't exist.");
        }

        Ok(self.node_id)
    }
}

/// Refuses a host the panel can't sign in to, saying why.
async fn check(credentials: Credentials<'_>) -> laravel::Result<()> {
    let (host, port) = (credentials.host.to_owned(), credentials.port);
    if let Err(error) = databases::check(credentials).await {
        tracing::info!(%error, "couldn't sign in to a database host");
        // The innermost error is the host's own answer, like "Access denied"; the outer ones are the driver's.
        let reason = error
            .chain()
            .last()
            .map_or_else(|| error.to_string(), ToString::to_string);
        invalid!(host => format!("Couldn't sign in to {host}:{port} with these details: {reason}"));
    }

    Ok(())
}

/// Add a host. The panel signs in to it first, and refuses it if it can't.
#[utoipa::path(
    post,
    path = "/api/v1/admin/database-hosts", operation_id = "createDatabaseHost",
    tag = "admin",
    request_body = DatabaseHostInput,
    responses((status = 201, body = DatabaseHostDetails), (status = 422))
)]
pub async fn store(Valid(input): Valid<DatabaseHostInput>) -> laravel::Result<(StatusCode, Json<DatabaseHostDetails>)> {
    let address = input.host()?;
    let node_id = input.node_id().await?;
    let username = input.username.trim();
    let password = input.password.clone().unwrap_or_default();
    check(Credentials {
        host: &address,
        port: input.port,
        username,
        password: &password,
    })
    .await?;

    let host = create!(DatabaseHost {
        name: input.name.trim(),
        host: address,
        port: input.port,
        username,
        password,
        node_id,
    })
    .await?;

    Ok((StatusCode::CREATED, Json(find(host.id).await?)))
}

/// One host, with the databases on it.
#[utoipa::path(
    get,
    path = "/api/v1/admin/database-hosts/{database_host}", operation_id = "getDatabaseHost",
    tag = "admin",
    params(("database_host" = u64, Path)),
    responses((status = 200, body = DatabaseHostDetails), (status = 404))
)]
pub async fn show(host: DatabaseHost) -> laravel::Result<Json<DatabaseHostDetails>> {
    Ok(Json(find(host.id).await?))
}

/// Change a host. The panel signs in with the new details first.
#[utoipa::path(
    put,
    path = "/api/v1/admin/database-hosts/{database_host}", operation_id = "updateDatabaseHost",
    tag = "admin",
    params(("database_host" = u64, Path)),
    request_body = DatabaseHostInput,
    responses((status = 200, body = DatabaseHostDetails), (status = 404), (status = 422))
)]
pub async fn update(
    mut host: DatabaseHost,
    Valid(input): Valid<DatabaseHostInput>,
) -> laravel::Result<Json<DatabaseHostDetails>> {
    let address = input.host()?;
    let node_id = input.node_id().await?;
    let password = match input.password.as_deref().filter(|password| !password.is_empty()) {
        Some(password) => password.to_owned(),
        None => host.password.to_string(),
    };
    let username = input.username.trim();
    check(Credentials {
        host: &address,
        port: input.port,
        username,
        password: &password,
    })
    .await?;

    update!(host {
        name: input.name.trim(),
        host: address,
        port: input.port,
        username,
        password,
        node_id,
    })
    .await?;

    Ok(Json(find(host.id).await?))
}

/// Delete a host. One with databases can't be deleted; delete them first.
#[utoipa::path(
    delete,
    path = "/api/v1/admin/database-hosts/{database_host}", operation_id = "deleteDatabaseHost",
    tag = "admin",
    params(("database_host" = u64, Path)),
    responses((status = 204), (status = 404), (status = 409, description = "It has databases"))
)]
pub async fn destroy(host: DatabaseHost) -> laravel::Result<NoContent> {
    let used = Database::query()
        .filter(Database::database_host_id.eq(host.id))
        .exists()
        .await?;
    if used {
        return Err(laravel::abort_with(
            409,
            "This host has databases. Delete them before deleting the host.",
        ));
    }
    DatabaseHost::query()
        .filter(DatabaseHost::id.eq(host.id))
        .delete()
        .await?;

    Ok(NoContent)
}

async fn find(id: u64) -> laravel::Result<DatabaseHostDetails> {
    let host = DatabaseHost::query()
        .filter(DatabaseHost::id.eq(id))
        .with(DatabaseHost::node)
        .first_or_fail()
        .await?;
    let databases = Database::query()
        .filter(Database::database_host_id.eq(id))
        .with(Database::server)
        .order_by(Database::database)
        .get()
        .await?;

    Ok(DatabaseHostDetails {
        host: DatabaseHostResource::new(&host, host.node.as_ref(), databases.len() as u64),
        databases: databases
            .iter()
            .map(|database| {
                let server: &Server = &database.server;
                HostDatabase {
                    id: database.id,
                    name: database.database.clone(),
                    username: database.username.clone(),
                    remote: database.remote.clone(),
                    server: HostServer {
                        id: server.id,
                        name: server.name.clone(),
                        short_id: server.short_id.clone(),
                    },
                }
            })
            .collect(),
    })
}
