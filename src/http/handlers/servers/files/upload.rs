use laravel::prelude::*;

use super::download::SignedUrl;
use crate::http::server_access::ClientServer;
use crate::permissions::Permission;
use crate::wings::jwt;

/// Get a one-time URL to upload files to Wings. The browser posts them as `files` in a multipart form, with the
/// target directory as a `directory` query parameter.
#[utoipa::path(
    get,
    path = "/api/v1/servers/{server}/files/upload", operation_id = "getMyServerFileUpload",
    tag = "files",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    responses((status = 200, body = SignedUrl), (status = 403), (status = 404), (status = 409))
)]
pub async fn show(access: ClientServer) -> laravel::Result<Json<SignedUrl>> {
    // An upload may replace files as well as add them.
    access.authorize(Permission::FileCreate)?;
    access.authorize(Permission::FileUpdate)?;

    let token = jwt::file_upload(&access.node, &access.user, access.server.uuid)?;

    Ok(Json(SignedUrl {
        url: format!("{}/upload/file?token={token}", access.node.connection_address()),
    }))
}
