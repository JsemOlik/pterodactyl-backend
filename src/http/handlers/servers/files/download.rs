use laravel::prelude::*;
use serde::Serialize;
use utoipa::ToSchema;

use super::contents::FileQuery;
use crate::http::server_access::ClientServer;
use crate::permissions::Permission;
use crate::wings::jwt;

/// A URL the browser uses with Wings directly. It works once, within fifteen minutes.
#[derive(Serialize, ToSchema)]
pub struct SignedUrl {
    pub url: String,
}

/// Get a one-time URL to download a file from Wings.
#[utoipa::path(
    get,
    path = "/api/v1/servers/{server}/files/download", operation_id = "getMyServerFileDownload",
    tag = "files",
    params(
        ("server" = String, Path, description = "The server's UUID or short id"),
        ("file" = String, Query, description = "The file to download"),
    ),
    responses((status = 200, body = SignedUrl), (status = 403), (status = 404), (status = 409))
)]
pub async fn show(
    access: ClientServer,
    Query(query): Query<FileQuery>,
    request: Request,
) -> laravel::Result<Json<SignedUrl>> {
    access.authorize(Permission::FileReadContent)?;

    let token = jwt::file_download(&access.node, &access.user, access.server.uuid, &query.file)?;
    access
        .activity("server:file.download", &request)
        .property("file", &query.file)
        .log()
        .await?;

    Ok(Json(SignedUrl {
        url: format!("{}/download/file?token={token}", access.node.connection_address()),
    }))
}
