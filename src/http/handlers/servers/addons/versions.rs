use laravel::prelude::*;
use serde::Deserialize;

use super::supported;
use crate::addons::{self, AddonLoader, AddonProvider, AddonVersion, Target};
use crate::http::server_access::ClientServer;
use crate::permissions::Permission;

#[derive(Deserialize)]
pub struct Project {
    provider: AddonProvider,
    project: String,
}

#[laravel::query]
pub struct VersionFilters {
    loader: AddonLoader,
    #[validate(max_length(32))]
    game_version: Option<String>,
}

/// A project's versions for this kind of server, newest first.
#[utoipa::path(
    get,
    path = "/api/v1/servers/{server}/addons/{provider}/{project}/versions", operation_id = "listMyServerAddonVersions",
    tag = "addons",
    params(
        ("server" = String, Path, description = "The server's UUID or short id"),
        ("provider" = inline(AddonProvider), Path),
        ("project" = String, Path, description = "The project's id on the site"),
        ("loader" = inline(AddonLoader), Query),
        ("game_version" = Option<String>, Query, description = "Only versions for this one. Ignored for proxies"),
    ),
    responses(
        (status = 200, body = Vec<AddonVersion>),
        (status = 403),
        (status = 404),
        (status = 409),
        (status = 422),
        (status = 502, description = "The site couldn't be reached")
    )
)]
pub async fn index(
    access: ClientServer,
    Params(Project { provider, project }): Params<Project>,
    Query(filters): Query<VersionFilters>,
) -> laravel::Result<Json<Vec<AddonVersion>>> {
    access.authorize(Permission::FileRead)?;
    supported(&access)?;

    let target = Target::new(filters.loader, filters.game_version);

    Ok(Json(addons::versions(provider, &target, &project).await?))
}
