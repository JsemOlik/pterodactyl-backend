use laravel::http::NoContent;
use laravel::validation::ValidRequest;
use utoipa::ToSchema;

use crate::http::server_access::ClientServer;
use crate::permissions::Permission;
use crate::wings::files::{self, Chmod};

#[laravel::input]
#[derive(ToSchema)]
pub struct FileMode {
    #[validate(required, max_length(4096))]
    file: String,
    /// The permission bits in octal, like `644` or `0755`.
    #[validate(required, regex("^[0-7]{3,4}$"))]
    mode: String,
}

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct ChmodFiles {
    /// The directory the files are in (default `/`).
    #[validate(max_length(4096))]
    root: Option<String>,
    #[validate(bail, required, max_items(1000))]
    files: Vec<FileMode>,
}

/// Change files' permission bits.
#[utoipa::path(
    post,
    path = "/api/v1/servers/{server}/files/chmod", operation_id = "chmodMyServerFiles",
    tag = "files",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    request_body = ChmodFiles,
    responses((status = 204), (status = 403), (status = 404), (status = 409), (status = 422), (status = 502))
)]
pub async fn update(access: ClientServer, input: ValidRequest<ChmodFiles>) -> laravel::Result<NoContent> {
    access.authorize(Permission::FileUpdate)?;

    let root = input.root.as_deref().unwrap_or("/");
    let modes: Vec<Chmod> = input
        .files
        .iter()
        .map(|file| Chmod {
            file: &file.file,
            mode: &file.mode,
        })
        .collect();
    files::chmod(&access.node, &access.server, root, &modes)
        .await
        .map_err(|error| files::error(&access.node, &access.server, error))?;
    access
        .activity("server:file.chmod", input.request())
        .property("directory", root)
        .property("files", &modes)
        .log()
        .await?;

    Ok(NoContent)
}
