use laravel::http::{NoContent, Request};
use laravel::prelude::*;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::supported;
use crate::addons::{self, AddonFolder, AddonProvider};
use crate::http::server_access::{ClientServer, ServerAccess};
use crate::models::ServerAddon;
use crate::permissions::Permission;
use crate::wings::files::{self, FileObject};

/// A jar in the server's plugins or mods folder.
#[derive(Serialize, ToSchema)]
pub struct InstalledAddon {
    pub file: String,
    /// In bytes.
    pub size: Option<u64>,
    /// Where it came from, when the panel installed it.
    pub source: Option<AddonSource>,
}

#[derive(Serialize, ToSchema)]
pub struct AddonSource {
    pub provider: AddonProvider,
    pub project_id: String,
    pub version_id: String,
    pub version_name: String,
    pub name: String,
    pub icon_url: Option<String>,
    pub page_url: String,
}

impl From<ServerAddon> for AddonSource {
    fn from(addon: ServerAddon) -> Self {
        Self {
            provider: addon.provider,
            project_id: addon.project_id,
            version_id: addon.version_id,
            version_name: addon.version_name,
            name: addon.name,
            icon_url: addon.icon_url,
            page_url: addon.page_url,
        }
    }
}

/// The jars in the folder. None when the server doesn't have the folder yet.
pub async fn jars(access: &ServerAccess, folder: AddonFolder) -> laravel::Result<Vec<FileObject>> {
    let failed = |error| files::error(&access.node, &access.server, error);
    // Wings fails on a folder that isn't there.
    let root = files::list(&access.node, &access.server, "/").await.map_err(failed)?;
    if !root.iter().any(|file| file.directory && file.name == folder.name()) {
        return Ok(Vec::new());
    }
    let listed = files::list(&access.node, &access.server, &format!("/{}", folder.name()))
        .await
        .map_err(failed)?;

    Ok(listed
        .into_iter()
        .filter(|file| !file.directory && addons::is_jar_name(&file.name))
        .collect())
}

#[laravel::query]
pub struct InstalledFilters {
    folder: AddonFolder,
}

/// The plugins or mods on the server, whoever put them there.
#[utoipa::path(
    get,
    path = "/api/v1/servers/{server}/addons/installed", operation_id = "listMyServerInstalledAddons",
    tag = "addons",
    params(
        ("server" = String, Path, description = "The server's UUID or short id"),
        ("folder" = inline(AddonFolder), Query),
    ),
    responses(
        (status = 200, body = Vec<InstalledAddon>),
        (status = 403),
        (status = 404),
        (status = 409),
        (status = 502)
    )
)]
pub async fn index(
    access: ClientServer,
    Query(filters): Query<InstalledFilters>,
) -> laravel::Result<Json<Vec<InstalledAddon>>> {
    access.authorize(Permission::FileRead)?;
    supported(&access)?;

    let jars = jars(&access, filters.folder).await?;
    let mut known = ServerAddon::query()
        .filter(ServerAddon::server_id.eq(access.server.id) & ServerAddon::folder.eq(filters.folder))
        .get()
        .await?;

    Ok(Json(
        jars.into_iter()
            .map(|jar| {
                let index = known.iter().position(|addon| addon.file == jar.name);
                InstalledAddon {
                    size: u64::try_from(jar.size).ok(),
                    source: index.map(|index| known.swap_remove(index).into()),
                    file: jar.name,
                }
            })
            .collect(),
    ))
}

#[derive(Deserialize)]
pub struct InstalledFile {
    folder: AddonFolder,
    file: String,
}

/// Delete a plugin or mod from the server. Its settings stay.
#[utoipa::path(
    delete,
    path = "/api/v1/servers/{server}/addons/installed/{folder}/{file}", operation_id = "removeMyServerAddon",
    tag = "addons",
    params(
        ("server" = String, Path, description = "The server's UUID or short id"),
        ("folder" = inline(AddonFolder), Path),
        ("file" = String, Path, description = "The jar's name"),
    ),
    responses((status = 204), (status = 403), (status = 404), (status = 409), (status = 502))
)]
pub async fn destroy(
    access: ClientServer,
    Params(InstalledFile { folder, file }): Params<InstalledFile>,
    request: Request,
) -> laravel::Result<NoContent> {
    access.authorize(Permission::FileDelete)?;
    supported(&access)?;
    if !addons::is_jar_name(&file) {
        return Err(laravel::abort(404));
    }

    let directory = format!("/{}", folder.name());
    files::delete(&access.node, &access.server, &directory, std::slice::from_ref(&file))
        .await
        .map_err(|error| files::error(&access.node, &access.server, error))?;

    let row = ServerAddon::first_where(
        ServerAddon::server_id.eq(access.server.id) & ServerAddon::folder.eq(folder) & ServerAddon::file.eq(&file),
    )
    .await?;
    let name = row.as_ref().map_or_else(|| file.clone(), |addon| addon.name.clone());
    if let Some(row) = row {
        ServerAddon::query().filter(ServerAddon::id.eq(row.id)).delete().await?;
    }
    access
        .activity("server:addon.remove", &request)
        .property("name", name)
        .property("file", format!("{directory}/{file}"))
        .log()
        .await?;

    Ok(NoContent)
}
