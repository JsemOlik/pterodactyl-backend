use laravel::http::NoContent;
use laravel::validation::ValidRequest;
use utoipa::ToSchema;

use crate::http::server_access::ClientServer;
use crate::permissions::Permission;
use crate::wings::files;

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct CopyFile {
    /// The file to copy. The copy goes next to it, named like `name copy.ext`.
    #[validate(required, max_length(4096))]
    location: String,
}

/// Copy a file.
#[utoipa::path(
    post,
    path = "/api/v1/servers/{server}/files/copy", operation_id = "copyMyServerFile",
    tag = "files",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    request_body = CopyFile,
    responses((status = 204), (status = 403), (status = 404), (status = 409), (status = 422), (status = 502))
)]
pub async fn store(access: ClientServer, input: ValidRequest<CopyFile>) -> laravel::Result<NoContent> {
    access.authorize(Permission::FileCreate)?;

    files::copy(&access.node, &access.server, &input.location)
        .await
        .map_err(|error| files::error(&access.node, &access.server, error))?;
    access
        .activity("server:file.copy", input.request())
        .property("file", &input.location)
        .log()
        .await?;

    Ok(NoContent)
}
