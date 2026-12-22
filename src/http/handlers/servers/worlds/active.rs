use laravel::http::NoContent;
use laravel::validation::ValidRequest;
use utoipa::ToSchema;

use super::{WorldName, checked_seed, ready, supported};
use crate::http::server_access::ClientServer;
use crate::permissions::Permission;
use crate::wings::files;
use crate::worlds;

/// Run another of the server's worlds from its next start.
#[utoipa::path(
    put,
    path = "/api/v1/servers/{server}/worlds/active", operation_id = "switchMyServerWorld",
    tag = "worlds",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    request_body = WorldName,
    responses(
        (status = 204),
        (status = 403),
        (status = 404),
        (status = 409, description = "The server isn't stopped, or can't be used"),
        (status = 422),
        (status = 502)
    )
)]
pub async fn update(access: ClientServer, input: ValidRequest<WorldName>) -> laravel::Result<NoContent> {
    access.authorize(Permission::FileUpdate)?;
    supported(&access)?;

    let root = ready(&access).await?;
    let old = root.active();
    worlds::folders_of(&access.node, &access.server, &root, &input.name).await?;
    worlds::activate(&access.node, &access.server, &root, &input.name, None)
        .await
        .map_err(|error| files::error(&access.node, &access.server, error))?;
    access
        .activity("server:world.switch", input.request())
        .property("old", old)
        .property("name", &input.name)
        .log()
        .await?;

    Ok(NoContent)
}

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct ResetWorld {
    /// The world the server runs, so nothing else is deleted if that changed meanwhile.
    #[validate(required, max_length(255))]
    name: String,
    /// What the new world is generated from. Random when empty.
    #[validate(max_length(100))]
    seed: Option<String>,
    /// Leave data packs and the settings mods and Paper keep in the world.
    #[serde(default)]
    keep_settings: bool,
}

/// Delete the world the server runs, players' inventories included, so it makes a new one the next time it starts.
#[utoipa::path(
    post,
    path = "/api/v1/servers/{server}/worlds/reset", operation_id = "resetMyServerWorld",
    tag = "worlds",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    request_body = ResetWorld,
    responses(
        (status = 204),
        (status = 403),
        (status = 404),
        (status = 409, description = "The server isn't stopped, or runs another world"),
        (status = 422),
        (status = 502)
    )
)]
pub async fn reset(access: ClientServer, input: ValidRequest<ResetWorld>) -> laravel::Result<NoContent> {
    access.authorize(Permission::FileDelete)?;
    access.authorize(Permission::FileUpdate)?;
    supported(&access)?;
    let seed = checked_seed(input.seed.as_ref())?;

    let root = ready(&access).await?;
    if root.active() != input.name {
        return Err(laravel::abort_with(
            409,
            "The server runs another world now. Load the page again.",
        ));
    }
    let failed = |error| files::error(&access.node, &access.server, error);
    let folders = worlds::folders_of(&access.node, &access.server, &root, &input.name).await?;
    // First, so a full disk or a refusal comes before anything is gone.
    worlds::activate(&access.node, &access.server, &root, &input.name, Some(seed))
        .await
        .map_err(failed)?;
    worlds::clear(&access.node, &access.server, &folders, input.keep_settings)
        .await
        .map_err(failed)?;
    access
        .activity("server:world.reset", input.request())
        .property("name", &input.name)
        .log()
        .await?;

    Ok(NoContent)
}
