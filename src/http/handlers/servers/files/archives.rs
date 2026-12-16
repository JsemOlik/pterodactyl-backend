use laravel::prelude::*;
use laravel::validation::ValidRequest;

use super::delete::FileSelection;
use crate::http::server_access::ClientServer;
use crate::permissions::Permission;
use crate::wings::files::{self, FileObject};

/// Archive files into a new `.tar.gz` in the same directory.
#[utoipa::path(
    post,
    path = "/api/v1/servers/{server}/files/compress", operation_id = "compressMyServerFiles",
    tag = "files",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    request_body = FileSelection,
    responses(
        (status = 200, body = FileObject, description = "The new archive"),
        (status = 403),
        (status = 404),
        (status = 409, description = "The server is busy, or out of disk space"),
        (status = 422),
        (status = 502)
    )
)]
pub async fn store(access: ClientServer, input: ValidRequest<FileSelection>) -> laravel::Result<Json<FileObject>> {
    access.authorize(Permission::FileArchive)?;

    let archive = files::compress(&access.node, &access.server, input.root(), &input.files)
        .await
        .map_err(|error| files::error(&access.node, &access.server, error))?;
    access
        .activity("server:file.compress", input.request())
        .property("directory", input.root())
        .property("files", &input.files)
        .log()
        .await?;

    Ok(Json(archive))
}
