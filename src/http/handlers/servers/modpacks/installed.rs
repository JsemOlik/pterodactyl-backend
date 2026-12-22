use laravel::db::{self, Json as Stored};
use laravel::http::{NoContent, Request, client};
use laravel::model::{create, update};
use laravel::prelude::*;
use laravel::str::Uuid;
use laravel::validation::ValidRequest;
use serde::Serialize;
use utoipa::ToSchema;

use super::supported;
use crate::addons::{AddonFolder, AddonLoader};
use crate::http::handlers::servers::{ServerResource, resource};
use crate::http::server_access::{ClientServer, ServerAccess};
use crate::models::{ServerAddon, ServerModpack};
use crate::modpacks::script::{self, Keep};
use crate::modpacks::{self, MissingMod, ModpackProvider};
use crate::permissions::Permission;
use crate::wings::files;

/// The modpack the server runs.
#[derive(Serialize, ToSchema)]
pub struct InstalledModpack {
    pub provider: ModpackProvider,
    pub project_id: String,
    pub version_id: String,
    pub version_name: String,
    pub name: String,
    pub icon_url: Option<String>,
    pub page_url: String,
    pub game_version: String,
    pub loader: AddonLoader,
    pub loader_version: String,
    /// Mods that have to be added by hand.
    pub missing: Vec<MissingMod>,
    /// Whether the last install went through to the end.
    pub complete: bool,
    /// The file on the server that says what the install did.
    pub log: &'static str,
}

/// The modpack, or `null` when the server doesn't run one.
#[derive(Serialize, ToSchema)]
pub struct CurrentModpack {
    pub modpack: Option<InstalledModpack>,
}

async fn find(access: &ServerAccess) -> laravel::Result<Option<ServerModpack>> {
    ServerModpack::first_where(ServerModpack::server_id.eq(access.server.id)).await
}

/// Whether the pack's last install wrote its marker.
async fn is_complete(access: &ServerAccess, modpack: &ServerModpack) -> Result<bool, client::Error> {
    // Wings fails on a file that isn't there.
    let root = files::list(&access.node, &access.server, "/").await?;
    if !root.iter().any(|file| file.name == script::MARKER) {
        return Ok(false);
    }
    let marker = files::contents(&access.node, &access.server, script::MARKER, 200)
        .await?
        .unwrap_or_default();

    Ok(String::from_utf8_lossy(&marker).trim() == modpack.install_id.to_string())
}

/// Which modpack the server runs, and whether installing it worked.
#[utoipa::path(
    get,
    path = "/api/v1/servers/{server}/modpack", operation_id = "getMyServerModpack",
    tag = "modpacks",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    responses(
        (status = 200, body = CurrentModpack),
        (status = 403),
        (status = 404),
        (status = 409),
        (status = 502)
    )
)]
pub async fn show(access: ClientServer) -> laravel::Result<Json<CurrentModpack>> {
    access.authorize(Permission::FileRead)?;
    supported(&access)?;
    let Some(modpack) = find(&access).await? else {
        return Ok(Json(CurrentModpack { modpack: None }));
    };

    let complete = is_complete(&access, &modpack)
        .await
        .map_err(|error| files::error(&access.node, &access.server, error))?;

    Ok(Json(CurrentModpack {
        modpack: Some(InstalledModpack {
            provider: modpack.provider,
            project_id: modpack.project_id,
            version_id: modpack.version_id,
            version_name: modpack.version_name,
            name: modpack.name,
            icon_url: modpack.icon_url,
            page_url: modpack.page_url,
            game_version: modpack.game_version,
            loader: modpack.loader,
            loader_version: modpack.loader_version,
            missing: modpack.missing.0,
            complete,
            log: script::LOG,
        }),
    }))
}

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct InstallModpack {
    provider: ModpackProvider,
    #[validate(required, max_length(64))]
    project_id: String,
    /// One of the modpack's versions.
    #[validate(required, max_length(64))]
    version_id: String,
    /// Delete everything on the server first, the world included.
    #[serde(default)]
    delete_files: bool,
}

/// Make the server run a modpack. Replaces its mods, startup command and Docker image, and installs the pack the way
/// a server is installed: the server stops, and can't be used until that's done.
#[utoipa::path(
    post,
    path = "/api/v1/servers/{server}/modpack", operation_id = "installMyServerModpack",
    tag = "modpacks",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    request_body = InstallModpack,
    responses(
        (status = 202, body = ServerResource),
        (status = 403),
        (status = 404, description = "There's no such modpack or version"),
        (status = 409, description = "The server can't be used, or skips install scripts"),
        (status = 422, description = "The panel can't install this version"),
        (status = 429),
        (status = 502, description = "The site or Wings couldn't be reached, so nothing changed")
    )
)]
pub async fn store(
    mut access: ClientServer,
    input: ValidRequest<InstallModpack>,
) -> laravel::Result<(StatusCode, Json<ServerResource>)> {
    for permission in [
        Permission::SettingsReinstall,
        Permission::FileCreate,
        Permission::FileUpdate,
        Permission::FileDelete,
    ] {
        access.authorize(permission)?;
    }
    supported(&access)?;
    if access.server.skip_scripts {
        return Err(laravel::abort_with(
            409,
            "An administrator turned off install scripts for this server, which modpacks need.",
        ));
    }

    let versions = modpacks::versions(input.provider, &input.project_id).await?;
    let version = versions
        .iter()
        .find(|version| version.id == input.version_id)
        .ok_or_else(|| laravel::abort_with(404, "The modpack doesn't have that version any more."))?;
    let project = modpacks::project(input.provider, &input.project_id).await?;
    let plan = modpacks::plan(input.provider, &input.project_id, &version.id).await?;

    let previous = find(&access).await?;
    let install_id = Uuid::new_v4();
    let install = script::build(&plan, install_id);
    let same_pack = previous
        .as_ref()
        .is_some_and(|old| old.provider == input.provider && old.project_id == project.project_id);
    let keep = if input.delete_files {
        Keep::Nothing
    } else if same_pack {
        Keep::Pack
    } else {
        Keep::Files
    };

    let node = access.node.clone();
    let server = &mut access.0.server;
    let (old_startup, old_image) = (server.startup.clone(), server.image.clone());
    // From before the first pack, not from the one that's replaced.
    let (egg_startup, egg_image) = previous.as_ref().map_or_else(
        || (old_startup.clone(), old_image.clone()),
        |old| (old.previous_startup.clone(), old.previous_image.clone()),
    );
    db::transaction(async |_| {
        ServerModpack::query()
            .filter(ServerModpack::server_id.eq(server.id))
            .delete()
            .await?;
        create!(ServerModpack {
            server_id: server.id,
            install_id,
            provider: input.provider,
            project_id: &project.project_id,
            version_id: &version.id,
            version_name: &version.name,
            name: &project.name,
            icon_url: project.icon_url.clone(),
            page_url: &project.page_url,
            game_version: &plan.game_version,
            loader: plan.loader,
            loader_version: &plan.loader_version,
            missing: Stored(plan.missing.clone()),
            container: &install.container,
            script: &install.script,
            keep,
            previous_startup: egg_startup,
            previous_image: egg_image,
        })
        .await?;
        update!(server {
            startup: &install.startup,
            image: &install.image,
        })
        .await
    })
    .await?;

    // Wings asks for the script right away, so it had to be saved before.
    if let Err(error) = server.reinstall(&node).await {
        db::transaction(async |_| {
            ServerModpack::query()
                .filter(ServerModpack::server_id.eq(server.id))
                .delete()
                .await?;
            if let Some(old) = previous {
                create!(ServerModpack {
                    server_id: old.server_id,
                    install_id: old.install_id,
                    provider: old.provider,
                    project_id: old.project_id,
                    version_id: old.version_id,
                    version_name: old.version_name,
                    name: old.name,
                    icon_url: old.icon_url,
                    page_url: old.page_url,
                    game_version: old.game_version,
                    loader: old.loader,
                    loader_version: old.loader_version,
                    missing: old.missing,
                    container: old.container,
                    script: old.script,
                    keep: old.keep,
                    previous_startup: old.previous_startup,
                    previous_image: old.previous_image,
                })
                .await?;
            }
            update!(server {
                startup: old_startup,
                image: old_image,
            })
            .await
        })
        .await?;
        return Err(error);
    }

    // The mods folder is replaced, so nothing in it came from the browser any more.
    ServerAddon::query()
        .filter(ServerAddon::server_id.eq(server.id) & ServerAddon::folder.eq(AddonFolder::Mods))
        .delete()
        .await?;
    access
        .activity("server:modpack.install", input.request())
        .property("name", &project.name)
        .property("version", &version.name)
        .property("provider", input.provider)
        .property("deleted_files", input.delete_files)
        .log()
        .await?;

    Ok((StatusCode::ACCEPTED, Json(resource(&access).await?)))
}

/// Go back to the startup command, Docker image and install script the server had before the modpack. Its files stay
/// until the server is reinstalled.
#[utoipa::path(
    delete,
    path = "/api/v1/servers/{server}/modpack", operation_id = "removeMyServerModpack",
    tag = "modpacks",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    responses((status = 204), (status = 403), (status = 404, description = "It runs no modpack"), (status = 409))
)]
pub async fn destroy(mut access: ClientServer, request: Request) -> laravel::Result<NoContent> {
    access.authorize(Permission::SettingsReinstall)?;
    let modpack = find(&access).await?.ok_or_else(|| laravel::abort(404))?;

    let server = &mut access.0.server;
    db::transaction(async |_| {
        ServerModpack::query()
            .filter(ServerModpack::id.eq(modpack.id))
            .delete()
            .await?;
        update!(server {
            startup: &modpack.previous_startup,
            image: &modpack.previous_image,
        })
        .await
    })
    .await?;
    access
        .activity("server:modpack.remove", &request)
        .property("name", &modpack.name)
        .property("version", &modpack.version_name)
        .log()
        .await?;

    Ok(NoContent)
}
