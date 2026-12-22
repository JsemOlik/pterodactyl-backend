use std::collections::HashMap;

use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::Serialize;
use utoipa::ToSchema;

use super::addons::supported;
use super::{ServerResource, Viewer, with_variables};
use crate::addons::{AddonLoader, AddonProvider};
use crate::http::server_access::{ClientServer, ServerAccess};
use crate::models::{Server, ServerAddon, ServerModpack, Subuser, User};
use crate::modpacks::ModpackProvider;
use crate::permissions::Permission;
use crate::updates;
use crate::workloads::Capability;

/// A plugin or mod with a newer version.
#[derive(Serialize, ToSchema)]
pub struct AddonUpdate {
    pub provider: AddonProvider,
    pub project_id: String,
    pub name: String,
    pub icon_url: Option<String>,
    pub page_url: String,
    pub version_name: String,
    pub latest_version_id: String,
    pub latest_version_name: String,
    /// Names of what the newer version needs that may not be on the server. Look at it before updating.
    pub needs: Vec<String>,
    /// What the newer version is for.
    pub loader: AddonLoader,
    pub game_version: Option<String>,
}

/// A modpack with a newer version for the same version of the game.
#[derive(Serialize, ToSchema)]
pub struct ModpackUpdate {
    pub provider: ModpackProvider,
    pub project_id: String,
    pub name: String,
    pub icon_url: Option<String>,
    pub page_url: String,
    pub version_name: String,
    pub latest_version_id: String,
    pub latest_version_name: String,
}

#[derive(Serialize, ToSchema)]
pub struct ServerUpdates {
    pub server: ServerResource,
    /// Why the server can't be used right now, if it can't.
    pub unavailable: Option<String>,
    /// When everything on it was last checked. Empty when something never was.
    #[schema(value_type = Option<String>, format = DateTime)]
    pub checked_at: Option<Timestamp>,
    pub addons: Vec<AddonUpdate>,
    pub modpack: Option<ModpackUpdate>,
}

#[derive(Serialize, ToSchema)]
pub struct CheckedUpdates {
    #[serde(flatten)]
    pub updates: ServerUpdates,
    /// Names of what couldn't be checked, usually because its site didn't answer.
    pub failed: Vec<String>,
}

fn updates(access: &ServerAccess, addons: Vec<ServerAddon>, modpack: Option<ServerModpack>) -> ServerUpdates {
    let checks = addons
        .iter()
        .map(|addon| addon.checked_at)
        .chain(modpack.iter().map(|pack| pack.checked_at));

    ServerUpdates {
        server: ServerResource::new(access, &access.server),
        unavailable: access.conflict().map(str::to_owned),
        // `None` sorts first.
        checked_at: checks.min().flatten(),
        addons: addons
            .into_iter()
            .filter_map(|addon| {
                Some(AddonUpdate {
                    latest_version_id: addon.latest_version_id?,
                    latest_version_name: addon.latest_version_name?,
                    loader: addon.loader?,
                    provider: addon.provider,
                    project_id: addon.project_id,
                    name: addon.name,
                    icon_url: addon.icon_url,
                    page_url: addon.page_url,
                    version_name: addon.version_name,
                    needs: addon.latest_needs.map(|needs| needs.0).unwrap_or_default(),
                    game_version: addon.game_version,
                })
            })
            .collect(),
        modpack: modpack.and_then(|pack| {
            Some(ModpackUpdate {
                latest_version_id: pack.latest_version_id?,
                latest_version_name: pack.latest_version_name?,
                provider: pack.provider,
                project_id: pack.project_id,
                name: pack.name,
                icon_url: pack.icon_url,
                page_url: pack.page_url,
                version_name: pack.version_name,
            })
        }),
    }
}

/// The user's servers with plugins, mods or a modpack the panel installed, and the newer versions the last check
/// found. Files put there by hand aren't tracked.
#[utoipa::path(
    get,
    path = "/api/v1/updates", operation_id = "listMyUpdates",
    tag = "addons",
    responses((status = 200, body = Vec<ServerUpdates>))
)]
pub async fn index(Authenticated(user): Authenticated<User>) -> laravel::Result<Json<Vec<ServerUpdates>>> {
    let viewer = Viewer::of(user).await?;
    let user_id = viewer.user.id;
    let servers = Server::query()
        .filter(Server::owner_id.eq(user_id) | Server::subusers.exists_where(Subuser::user_id.eq(user_id)))
        .with((Server::node, Server::egg, Server::allocation))
        .order_by(Server::name)
        .order_by(Server::id)
        .get()
        .await?;
    let ids: Vec<u64> = servers.iter().map(|server| server.id).collect();
    let mut addons: HashMap<u64, Vec<ServerAddon>> = HashMap::new();
    for addon in ServerAddon::query()
        .filter(ServerAddon::server_id.is_in(ids.clone()))
        .order_by(ServerAddon::name)
        .get()
        .await?
    {
        addons.entry(addon.server_id).or_default().push(addon);
    }
    let mut modpacks: HashMap<u64, ServerModpack> = ServerModpack::query()
        .filter(ServerModpack::server_id.is_in(ids))
        .get()
        .await?
        .into_iter()
        .map(|pack| (pack.server_id, pack))
        .collect();

    Ok(Json(
        servers
            .into_iter()
            .filter_map(|server| {
                let (addons, modpack) = (addons.remove(&server.id), modpacks.remove(&server.id));
                if addons.is_none() && modpack.is_none() {
                    return None;
                }
                let access = viewer.access(server);
                let visible =
                    access.server.capabilities().contains(&Capability::Addons) && access.can(Permission::FileRead);
                visible.then(|| updates(&access, addons.unwrap_or_default(), modpack))
            })
            .collect(),
    ))
}

/// Ask the sites for newer versions of what the panel put on this server. Every server is also checked once a day.
#[utoipa::path(
    post,
    path = "/api/v1/servers/{server}/updates/check", operation_id = "checkMyServerUpdates",
    tag = "addons",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    responses(
        (status = 200, body = CheckedUpdates),
        (status = 403),
        (status = 404),
        (status = 409),
        (status = 429),
        (status = 502, description = "Wings couldn't be reached")
    )
)]
pub async fn store(access: ClientServer) -> laravel::Result<Json<CheckedUpdates>> {
    access.authorize(Permission::FileRead)?;
    supported(&access)?;

    let server = with_variables(access.server.id).await?;
    let checked = updates::check(&access.node, &server).await?;
    let addons = ServerAddon::query()
        .filter(ServerAddon::server_id.eq(server.id))
        .order_by(ServerAddon::name)
        .get()
        .await?;
    let modpack = ServerModpack::first_where(ServerModpack::server_id.eq(server.id)).await?;
    let mut access = access.0;
    access.server = server;

    Ok(Json(CheckedUpdates {
        updates: updates(&access, addons, modpack),
        failed: checked.failed,
    }))
}
