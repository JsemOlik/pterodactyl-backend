use laravel::prelude::*;
use laravel::validation::ValidRequest;
use utoipa::ToSchema;

use super::{WorldName, root, supported};
use crate::http::server_access::ClientServer;
use crate::permissions::Permission;
use crate::worlds::{self, WorldTask, is_archive};

/// Pack a world, with its Nether and End, into an archive in the server's root, to download from there. Runs in the
/// background; the list of worlds says how it's going.
#[utoipa::path(
    post,
    path = "/api/v1/servers/{server}/worlds/export", operation_id = "exportMyServerWorld",
    tag = "worlds",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    request_body = WorldName,
    responses(
        (status = 202, body = WorldTask),
        (status = 403),
        (status = 404),
        (status = 409, description = "Another world is being packed or imported, or the server can't be used"),
        (status = 422),
        (status = 502)
    )
)]
pub async fn store(
    access: ClientServer,
    input: ValidRequest<WorldName>,
) -> laravel::Result<(StatusCode, Json<WorldTask>)> {
    access.authorize(Permission::FileArchive)?;
    supported(&access)?;

    let root = root(&access).await?;
    let folders = worlds::folders_of(&access.node, &access.server, &root, &input.name).await?;
    let activity = access
        .activity("server:world.export", input.request())
        .property("name", &input.name);
    let access = access.0;
    let task = worlds::export(access.node, access.server, &input.name, folders, activity).await?;

    Ok((StatusCode::ACCEPTED, Json(task)))
}

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct ImportWorld {
    /// An archive in the server's root.
    #[validate(required, max_length(255))]
    archive: String,
    /// What to call the world. It can't be there yet.
    #[validate(required, max_length(64))]
    name: String,
    /// Delete the archive once the world is there.
    #[serde(default)]
    delete_archive: bool,
}

/// Unpack a world from an archive, next to the ones the server has. Works for a world on its own, one in a folder, and
/// one with its Nether and End next to it. Runs in the background; the list of worlds says how it's going.
#[utoipa::path(
    post,
    path = "/api/v1/servers/{server}/worlds/import", operation_id = "importMyServerWorld",
    tag = "worlds",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    request_body = ImportWorld,
    responses(
        (status = 202, body = WorldTask),
        (status = 403),
        (status = 404, description = "There's no such archive"),
        (status = 409, description = "Another world is being packed or imported, or the server can't be used"),
        (status = 422),
        (status = 502)
    )
)]
pub async fn import(
    access: ClientServer,
    input: ValidRequest<ImportWorld>,
) -> laravel::Result<(StatusCode, Json<WorldTask>)> {
    access.authorize(Permission::FileCreate)?;
    access.authorize(Permission::FileUpdate)?;
    if input.delete_archive {
        access.authorize(Permission::FileDelete)?;
    }
    supported(&access)?;

    let root = root(&access).await?;
    let there = root
        .entries
        .iter()
        .any(|file| file.file && file.name == input.archive && is_archive(&file.name));
    if !there {
        return Err(laravel::abort_with(404, "The server has no such archive."));
    }
    let name = input.name.trim();
    root.check_new(name)?;
    let activity = access
        .activity("server:world.import", input.request())
        .property("name", name)
        .property("file", &input.archive);
    let access = access.0;
    let task = worlds::import(
        access.node,
        access.server,
        input.archive.clone(),
        name.to_owned(),
        input.delete_archive,
        activity,
    )
    .await?;

    Ok((StatusCode::ACCEPTED, Json(task)))
}
