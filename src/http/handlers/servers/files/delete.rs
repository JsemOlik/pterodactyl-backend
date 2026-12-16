use laravel::http::NoContent;
use laravel::validation::ValidRequest;
use utoipa::ToSchema;

use crate::http::server_access::ClientServer;
use crate::permissions::Permission;
use crate::wings::files;

/// Files in one directory.
#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct FileSelection {
    /// The directory the files are in (default `/`).
    #[validate(max_length(4096))]
    pub root: Option<String>,
    #[validate(bail, required, max_items(1000), each(max_length(4096)))]
    pub files: Vec<String>,
}

impl FileSelection {
    pub fn root(&self) -> &str {
        self.root.as_deref().unwrap_or("/")
    }
}

/// Delete files and folders.
#[utoipa::path(
    post,
    path = "/api/v1/servers/{server}/files/delete", operation_id = "deleteMyServerFiles",
    tag = "files",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    request_body = FileSelection,
    responses((status = 204), (status = 403), (status = 404), (status = 409), (status = 422), (status = 502))
)]
pub async fn store(access: ClientServer, input: ValidRequest<FileSelection>) -> laravel::Result<NoContent> {
    access.authorize(Permission::FileDelete)?;

    files::delete(&access.node, &access.server, input.root(), &input.files)
        .await
        .map_err(|error| files::error(&access.node, &access.server, error))?;
    access
        .activity("server:file.delete", input.request())
        .property("directory", input.root())
        .property("files", &input.files)
        .log()
        .await?;

    Ok(NoContent)
}
