use laravel::http::NoContent;
use laravel::validation::ValidRequest;
use utoipa::ToSchema;

use crate::http::server_access::ClientServer;
use crate::permissions::Permission;
use crate::wings::files;

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct ExtractArchive {
    /// The directory the archive is in, and where it's extracted (default `/`).
    #[validate(max_length(4096))]
    root: Option<String>,
    /// The archive's name.
    #[validate(required, max_length(4096))]
    file: String,
}

/// Extract an archive into its directory.
#[utoipa::path(
    post,
    path = "/api/v1/servers/{server}/files/decompress", operation_id = "decompressMyServerFile",
    tag = "files",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    request_body = ExtractArchive,
    responses((status = 204), (status = 403), (status = 404), (status = 409), (status = 422), (status = 502))
)]
pub async fn store(access: ClientServer, input: ValidRequest<ExtractArchive>) -> laravel::Result<NoContent> {
    // Extracting adds files and may overwrite others.
    access.authorize(Permission::FileCreate)?;
    access.authorize(Permission::FileUpdate)?;

    let root = input.root.as_deref().unwrap_or("/");
    files::decompress(&access.node, &access.server, root, &input.file)
        .await
        .map_err(|error| files::error(&access.node, &access.server, error))?;
    access
        .activity("server:file.decompress", input.request())
        .property("directory", root)
        .property("files", &input.file)
        .log()
        .await?;

    Ok(NoContent)
}
