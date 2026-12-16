use laravel::http::NoContent;
use laravel::validation::ValidRequest;
use utoipa::ToSchema;

use crate::http::server_access::ClientServer;
use crate::permissions::Permission;
use crate::wings::files::{self, Pull};

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct PullFile {
    /// What to download. Wings refuses addresses on private networks.
    #[validate(required, url, max_length(2048))]
    url: String,
    /// Where to put it (default `/`).
    #[validate(max_length(4096))]
    directory: Option<String>,
    /// The name to save it as. Without one, Wings takes it from the URL, or from the response when `use_header` is set.
    #[validate(max_length(255))]
    filename: Option<String>,
    #[serde(default)]
    use_header: bool,
    /// Wait for the download to finish before answering.
    #[serde(default)]
    foreground: bool,
}

/// Have Wings download a file from the internet into the server.
#[utoipa::path(
    post,
    path = "/api/v1/servers/{server}/files/pull", operation_id = "pullMyServerFile",
    tag = "files",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    request_body = PullFile,
    responses(
        (status = 204),
        (status = 403),
        (status = 404),
        (status = 409),
        (status = 422),
        (status = 429, description = "Five pulls per ten minutes"),
        (status = 502)
    )
)]
pub async fn store(access: ClientServer, input: ValidRequest<PullFile>) -> laravel::Result<NoContent> {
    access.authorize(Permission::FileCreate)?;
    access.authorize(Permission::FileUpdate)?;

    let directory = input.directory.as_deref().unwrap_or("/");
    let pull = Pull {
        url: &input.url,
        directory,
        file_name: input.filename.as_deref(),
        use_header: input.use_header,
        foreground: input.foreground,
    };
    files::pull(&access.node, &access.server, &pull)
        .await
        .map_err(|error| files::error(&access.node, &access.server, error))?;
    access
        .activity("server:file.pull", input.request())
        .property("directory", directory)
        .property("url", &input.url)
        .log()
        .await?;

    Ok(NoContent)
}
