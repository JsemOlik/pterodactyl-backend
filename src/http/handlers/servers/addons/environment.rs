use laravel::prelude::*;
use serde::Serialize;
use utoipa::ToSchema;

use super::supported;
use crate::addons::{self, AddonFolder, AddonLoader, AddonProvider, detect};
use crate::http::server_access::ClientServer;
use crate::permissions::Permission;

/// What the server runs, as far as its files say, and what can be picked instead.
#[derive(Serialize, ToSchema)]
pub struct AddonEnvironment {
    /// Empty when the files don't say, such as before the server first starts.
    pub loader: Option<AddonLoader>,
    pub game_version: Option<String>,
    pub loaders: Vec<LoaderOption>,
    /// Minecraft's releases, newest first.
    pub game_versions: Vec<String>,
    /// Whether an administrator has added the API key CurseForge needs.
    pub curseforge_enabled: bool,
}

#[derive(Serialize, ToSchema)]
pub struct LoaderOption {
    pub id: AddonLoader,
    pub folder: AddonFolder,
    /// The sites with something for it.
    pub providers: Vec<AddonProvider>,
    /// Proxies take every game version, so there's none to pick.
    pub is_proxy: bool,
}

#[utoipa::path(
    get,
    path = "/api/v1/servers/{server}/addons/environment", operation_id = "getMyServerAddonEnvironment",
    tag = "addons",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    responses(
        (status = 200, body = AddonEnvironment),
        (status = 403),
        (status = 404),
        (status = 409),
        (status = 502)
    )
)]
pub async fn show(access: ClientServer) -> laravel::Result<Json<AddonEnvironment>> {
    access.authorize(Permission::FileRead)?;
    supported(&access)?;

    let server = crate::http::handlers::servers::with_variables(access.server.id).await?;
    let detected = detect::detect(&access.node, &server)
        .await
        .map_err(|error| crate::wings::error(&access.node, &server, error))?;

    Ok(Json(AddonEnvironment {
        loader: detected.loader,
        game_version: detected.game_version,
        loaders: AddonLoader::ALL
            .into_iter()
            .map(|loader| LoaderOption {
                id: loader,
                folder: loader.folder(),
                providers: loader.providers().to_vec(),
                is_proxy: loader.is_proxy(),
            })
            .collect(),
        game_versions: addons::game_versions().await,
        curseforge_enabled: addons::curseforge_key().await?.is_some(),
    }))
}
