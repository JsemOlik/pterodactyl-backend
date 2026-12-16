use laravel::http::NoContent;
use laravel::prelude::*;

use super::authorize_write;
use crate::http::server_access::ClientServer;
use crate::permissions::Permission;
use crate::wings::files;

/// The largest file the editor opens: 4 MiB, as on the PHP panel.
pub const MAX_EDIT_SIZE: u64 = 4 * 1024 * 1024;

#[laravel::query]
pub struct FileQuery {
    /// The file, from the server's root.
    #[validate(required, max_length(4096))]
    pub file: String,
}

/// Read a file, for the editor.
#[utoipa::path(
    get,
    path = "/api/v1/servers/{server}/files/contents", operation_id = "getMyServerFileContents",
    tag = "files",
    params(
        ("server" = String, Path, description = "The server's UUID or short id"),
        ("file" = String, Query, description = "The file to read"),
    ),
    responses(
        (status = 200, content_type = "text/plain", body = String),
        (status = 403),
        (status = 404),
        (status = 409),
        (status = 413, description = "The file is larger than the editor opens (4 MiB)"),
        (status = 422, description = "The path is a directory, or isn't a regular file"),
        (status = 502)
    )
)]
pub async fn show(access: ClientServer, Query(query): Query<FileQuery>, request: Request) -> laravel::Result<Response> {
    access.authorize(Permission::FileReadContent)?;

    let contents = files::contents(&access.node, &access.server, &query.file, MAX_EDIT_SIZE)
        .await
        .map_err(|error| files::error(&access.node, &access.server, error))?
        .ok_or_else(|| laravel::abort_with(413, "This file is too large to open in the editor."))?;
    access
        .activity("server:file.read", &request)
        .property("file", &query.file)
        .log()
        .await?;

    Ok(contents
        .into_response()
        .with_header("content-type", "text/plain; charset=utf-8"))
}

/// Write a file, creating it if it isn't there. The request body is the file's new contents, as is.
#[utoipa::path(
    post,
    path = "/api/v1/servers/{server}/files/write", operation_id = "writeMyServerFile",
    tag = "files",
    params(
        ("server" = String, Path, description = "The server's UUID or short id"),
        ("file" = String, Query, description = "The file to write"),
    ),
    request_body(content = String, content_type = "text/plain"),
    responses((status = 204), (status = 403), (status = 404), (status = 409), (status = 422), (status = 502))
)]
pub async fn update(
    access: ClientServer,
    Query(query): Query<FileQuery>,
    request: Request,
) -> laravel::Result<NoContent> {
    authorize_write(&access, &query.file).await?;

    let body = request.content().map(|body| body.to_vec()).unwrap_or_default();
    files::write(&access.node, &access.server, &query.file, body)
        .await
        .map_err(|error| files::error(&access.node, &access.server, error))?;
    access
        .activity("server:file.write", &request)
        .property("file", &query.file)
        .log()
        .await?;

    Ok(NoContent)
}
