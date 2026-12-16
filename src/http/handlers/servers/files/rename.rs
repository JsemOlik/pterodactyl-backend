use laravel::http::NoContent;
use laravel::validation::ValidRequest;
use utoipa::ToSchema;

use crate::http::server_access::ClientServer;
use crate::permissions::Permission;
use crate::wings::files::{self, Rename};

#[laravel::input]
#[derive(ToSchema)]
pub struct RenameFile {
    #[validate(required, max_length(4096))]
    from: String,
    #[validate(required, max_length(4096))]
    to: String,
}

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct RenameFiles {
    /// The directory `from` and `to` are relative to (default `/`).
    #[validate(max_length(4096))]
    root: Option<String>,
    #[validate(bail, required, max_items(1000))]
    files: Vec<RenameFile>,
}

/// Rename or move files. A `to` with a directory in it moves the file there.
#[utoipa::path(
    put,
    path = "/api/v1/servers/{server}/files/rename", operation_id = "renameMyServerFiles",
    tag = "files",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    request_body = RenameFiles,
    responses((status = 204), (status = 403), (status = 404), (status = 409), (status = 422), (status = 502))
)]
pub async fn update(access: ClientServer, input: ValidRequest<RenameFiles>) -> laravel::Result<NoContent> {
    access.authorize(Permission::FileUpdate)?;

    let root = input.root.as_deref().unwrap_or("/");
    let renames: Vec<Rename> = input
        .files
        .iter()
        .map(|file| Rename {
            from: &file.from,
            to: &file.to,
        })
        .collect();
    files::rename(&access.node, &access.server, root, &renames)
        .await
        .map_err(|error| files::error(&access.node, &access.server, error))?;
    access
        .activity("server:file.rename", input.request())
        .property("directory", root)
        .property("files", &renames)
        .log()
        .await?;

    Ok(NoContent)
}
