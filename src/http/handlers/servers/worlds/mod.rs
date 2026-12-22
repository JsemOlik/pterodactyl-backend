//! The worlds of a Minecraft server.

pub mod active;
pub mod archives;

use laravel::http::NoContent;
use laravel::prelude::*;
use laravel::validation::ValidRequest;
use utoipa::ToSchema;

use crate::http::server_access::{ClientServer, ServerAccess};
use crate::permissions::Permission;
use crate::wings::files;
use crate::workloads::Capability;
use crate::worlds::{self, Root, Worlds};

/// Refuses servers whose game has no such worlds.
fn supported(access: &ServerAccess) -> laravel::Result<()> {
    if access.server.capabilities().contains(&Capability::Worlds) {
        Ok(())
    } else {
        Err(laravel::abort_with(404, "This server's game doesn't have worlds."))
    }
}

/// The root folder of a server that's stopped and has nothing else going on with its worlds.
async fn ready(access: &ServerAccess) -> laravel::Result<Root> {
    worlds::check_idle(&access.server).await?;
    worlds::check_stopped(&access.node, &access.server).await?;
    root(access).await
}

async fn root(access: &ServerAccess) -> laravel::Result<Root> {
    Root::load(&access.node, &access.server)
        .await
        .map_err(|error| files::error(&access.node, &access.server, error))
}

/// The server's worlds, and the archives that may have one.
#[utoipa::path(
    get,
    path = "/api/v1/servers/{server}/worlds", operation_id = "listMyServerWorlds",
    tag = "worlds",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    responses((status = 200, body = Worlds), (status = 403), (status = 404), (status = 409), (status = 502))
)]
pub async fn index(access: ClientServer) -> laravel::Result<Json<Worlds>> {
    access.authorize(Permission::FileRead)?;
    supported(&access)?;

    Ok(Json(worlds::all(&access.node, &access.server).await?))
}

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct NewWorld {
    #[validate(required, max_length(64))]
    name: String,
    /// What the world is generated from. Random when empty.
    #[validate(max_length(100))]
    seed: Option<String>,
}

/// A seed as the game reads it, which is up to the end of the line.
fn checked_seed(seed: Option<&String>) -> laravel::Result<&str> {
    let seed = seed.map(|seed| seed.trim()).unwrap_or_default();
    if seed.chars().any(char::is_control) {
        return Err(laravel::abort_with(422, "The seed has to be a single line."));
    }

    Ok(seed)
}

/// Have the server make a new world the next time it starts, and run that. The one it runs now stays.
#[utoipa::path(
    post,
    path = "/api/v1/servers/{server}/worlds", operation_id = "createMyServerWorld",
    tag = "worlds",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    request_body = NewWorld,
    responses(
        (status = 204),
        (status = 403),
        (status = 404),
        (status = 409, description = "The server isn't stopped, or can't be used"),
        (status = 422),
        (status = 502)
    )
)]
pub async fn store(access: ClientServer, input: ValidRequest<NewWorld>) -> laravel::Result<NoContent> {
    access.authorize(Permission::FileCreate)?;
    access.authorize(Permission::FileUpdate)?;
    supported(&access)?;
    let (name, seed) = (input.name.trim(), checked_seed(input.seed.as_ref())?);

    let root = ready(&access).await?;
    root.check_new(name)?;
    worlds::activate(&access.node, &access.server, &root, name, Some(seed))
        .await
        .map_err(|error| files::error(&access.node, &access.server, error))?;
    access
        .activity("server:world.create", input.request())
        .property("name", name)
        .log()
        .await?;

    Ok(NoContent)
}

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct WorldName {
    #[validate(required, max_length(255))]
    name: String,
}

/// Delete a world the server doesn't run, with its Nether and End.
#[utoipa::path(
    post,
    path = "/api/v1/servers/{server}/worlds/delete", operation_id = "deleteMyServerWorld",
    tag = "worlds",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    request_body = WorldName,
    responses(
        (status = 204),
        (status = 403),
        (status = 404),
        (status = 409, description = "It's the world the server runs, or the server isn't stopped"),
        (status = 422),
        (status = 502)
    )
)]
pub async fn destroy(access: ClientServer, input: ValidRequest<WorldName>) -> laravel::Result<NoContent> {
    access.authorize(Permission::FileDelete)?;
    supported(&access)?;

    // Plugins can load other worlds than the active one, so it has to be stopped for these too.
    let root = ready(&access).await?;
    if root.active() == input.name {
        return Err(laravel::abort_with(
            409,
            "The server runs this world. Switch to another one first, or reset it.",
        ));
    }
    let folders = worlds::folders_of(&access.node, &access.server, &root, &input.name).await?;
    worlds::clear(&access.node, &access.server, &folders, false)
        .await
        .map_err(|error| files::error(&access.node, &access.server, error))?;
    access
        .activity("server:world.delete", input.request())
        .property("name", &input.name)
        .log()
        .await?;

    Ok(NoContent)
}
