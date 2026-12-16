use laravel::http::NoContent;
use laravel::validation::ValidRequest;
use utoipa::ToSchema;

use crate::http::server_access::ClientServer;
use crate::permissions::Permission;
use crate::wings::files;

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct CreateFolder {
    /// The directory to create it in (default `/`).
    #[validate(max_length(4096))]
    root: Option<String>,
    #[validate(required, max_length(255))]
    name: String,
}

/// Create a folder.
#[utoipa::path(
    post,
    path = "/api/v1/servers/{server}/files/create-folder", operation_id = "createMyServerFolder",
    tag = "files",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    request_body = CreateFolder,
    responses((status = 204), (status = 403), (status = 404), (status = 409), (status = 422), (status = 502))
)]
pub async fn store(access: ClientServer, input: ValidRequest<CreateFolder>) -> laravel::Result<NoContent> {
    access.authorize(Permission::FileCreate)?;

    let root = input.root.as_deref().unwrap_or("/");
    files::create_directory(&access.node, &access.server, root, &input.name)
        .await
        .map_err(|error| files::error(&access.node, &access.server, error))?;
    access
        .activity("server:file.create-directory", input.request())
        .property("directory", root)
        .property("name", &input.name)
        .log()
        .await?;

    Ok(NoContent)
}
