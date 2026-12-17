use laravel::prelude::*;

use super::{DatabaseParams, DatabaseResource, find};
use crate::databases;
use crate::http::server_access::ClientServer;
use crate::models::DatabaseHost;
use crate::permissions::Permission;

/// Give the database's user a new password. Anything connected with the old one has to sign in again.
#[utoipa::path(
    post,
    path = "/api/v1/servers/{server}/databases/{database}/password", operation_id = "rotateMyServerDatabasePassword",
    tag = "databases",
    params(
        ("server" = String, Path, description = "The server's UUID or short id"),
        ("database" = u64, Path, description = "The database's id"),
    ),
    responses((status = 200, body = DatabaseResource), (status = 403), (status = 404), (status = 409), (status = 502))
)]
pub async fn store(
    access: ClientServer,
    Params(params): Params<DatabaseParams>,
    request: Request,
) -> laravel::Result<Json<DatabaseResource>> {
    access.authorize(Permission::DatabaseUpdate)?;
    let mut database = find(&access, &params).await?;
    let host = DatabaseHost::find_or_fail(database.database_host_id).await?;
    databases::rotate_password(&mut database)
        .await
        .map_err(|error| databases::error(&host, error))?;

    access
        .activity("server:database.rotate-password", &request)
        .subject(&database)
        .property("name", &database.database)
        .log()
        .await?;

    Ok(Json(DatabaseResource::new(&database, &host, &access)))
}
