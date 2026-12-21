use laravel::model::update;
use laravel::prelude::*;
use serde::Serialize;
use utoipa::ToSchema;

use crate::http::server_access::ClientServer;
use crate::models::Allocation;
use crate::wings;
use crate::workloads::ManagedDatabase;

#[derive(Serialize, ToSchema)]
pub struct Connection {
    host: String,
    port: i32,
    database: String,
    username: String,
}

#[derive(Serialize, ToSchema)]
pub struct Password {
    password: String,
}

fn authorize(access: &ClientServer) -> laravel::Result<&ManagedDatabase> {
    if !access.has_full_access() {
        return Err(laravel::abort(403));
    }
    access
        .server
        .egg
        .engine()
        .filter(|_| access.server.database_password.is_some())
        .ok_or_else(|| laravel::abort(404))
}

#[utoipa::path(
    get, path = "/api/v1/servers/{server}/connection", operation_id = "getMyServerConnection",
    tag = "servers",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    responses((status = 200, body = Connection), (status = 403), (status = 404), (status = 409))
)]
pub async fn show(access: ClientServer) -> laravel::Result<Json<Connection>> {
    let engine = authorize(&access)?;
    let allocation = Allocation::find_or_fail(access.server.allocation_id).await?;
    let host = allocation
        .ip_alias
        .filter(|alias| !alias.trim().is_empty())
        .unwrap_or_else(|| {
            if allocation.ip.is_unspecified() {
                access.node.fqdn.clone()
            } else {
                allocation.ip.to_string()
            }
        });
    Ok(Json(Connection {
        host,
        port: allocation.port,
        database: engine.database.into(),
        username: engine.username.into(),
    }))
}

fn secret(password: String) -> Response {
    Json(Password { password })
        .into_response()
        .with_headers([("cache-control", "no-store")])
}

#[utoipa::path(
    post, path = "/api/v1/servers/{server}/connection/password", operation_id = "revealMyServerPassword",
    tag = "servers",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    responses((status = 200, body = Password), (status = 403), (status = 404), (status = 409))
)]
pub async fn reveal(access: ClientServer, request: Request) -> laravel::Result<Response> {
    authorize(&access)?;
    let password = access
        .server
        .database_password
        .as_ref()
        .ok_or_else(|| laravel::abort(404))?
        .to_string();

    // Logged first, so a password is never shown without a record of it.
    access
        .activity("server:connection.reveal-password", &request)
        .log()
        .await?;

    Ok(secret(password))
}

/// The managed egg sets the role password before listening on its allocation.
#[utoipa::path(
    put, path = "/api/v1/servers/{server}/connection/password", operation_id = "rotateMyServerPassword",
    tag = "servers",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    responses((status = 200, body = Password), (status = 403), (status = 404), (status = 409), (status = 502))
)]
pub async fn update(mut access: ClientServer, request: Request) -> laravel::Result<Response> {
    authorize(&access)?;
    let details = wings::server_details(&access.node, &access.server)
        .await
        .map_err(|_| laravel::abort(502))?;
    if details.state != "offline" {
        return Err(laravel::abort_with(
            409,
            "Stop the server before rotating its password.",
        ));
    }
    let password = laravel::str::random(32);
    let server = &mut access.server;
    update!(server {
        database_password: &password
    })
    .await?;

    access
        .activity("server:connection.rotate-password", &request)
        .log()
        .await?;

    Ok(secret(password))
}
