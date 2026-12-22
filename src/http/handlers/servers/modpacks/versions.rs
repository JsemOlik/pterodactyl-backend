use laravel::prelude::*;
use serde::Deserialize;

use super::supported;
use crate::http::server_access::ClientServer;
use crate::modpacks::{self, ModpackProvider, ModpackVersion};
use crate::permissions::Permission;

#[derive(Deserialize)]
pub struct Project {
    provider: ModpackProvider,
    project: String,
}

/// A modpack's versions that can be installed, newest first.
#[utoipa::path(
    get,
    path = "/api/v1/servers/{server}/modpacks/{provider}/{project}/versions",
    operation_id = "listMyServerModpackVersions",
    tag = "modpacks",
    params(
        ("server" = String, Path, description = "The server's UUID or short id"),
        ("provider" = inline(ModpackProvider), Path),
        ("project" = String, Path, description = "The modpack's id on the site"),
    ),
    responses(
        (status = 200, body = Vec<ModpackVersion>),
        (status = 403),
        (status = 404),
        (status = 409),
        (status = 502, description = "The site couldn't be reached")
    )
)]
pub async fn index(
    access: ClientServer,
    Params(Project { provider, project }): Params<Project>,
) -> laravel::Result<Json<Vec<ModpackVersion>>> {
    access.authorize(Permission::FileRead)?;
    supported(&access)?;

    Ok(Json(modpacks::versions(provider, &project).await?))
}
