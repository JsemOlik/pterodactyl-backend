//! Modpacks: finding them on the sites that publish them, and making a Minecraft server run one.

pub mod installed;
pub mod versions;

use laravel::prelude::*;

use crate::http::server_access::{ClientServer, ServerAccess};
use crate::modpacks::{self, ModpackPage, ModpackProvider};
use crate::permissions::Permission;
use crate::workloads::Capability;

/// Refuses servers that can't run a modpack. Proxies take plugins, but have no world to play in.
fn supported(access: &ServerAccess) -> laravel::Result<()> {
    let capabilities = access.server.capabilities();
    if capabilities.contains(&Capability::Addons) && capabilities.contains(&Capability::Players) {
        Ok(())
    } else {
        Err(laravel::abort_with(404, "This server's game doesn't take modpacks."))
    }
}

#[laravel::query]
pub struct ModpackSearch {
    provider: ModpackProvider,
    #[validate(max_length(100))]
    query: Option<String>,
    #[default = 1]
    #[validate(min_value(1), max_value(100))]
    page: u64,
}

/// Look for modpacks on one site. Without a query, the most popular ones.
#[utoipa::path(
    get,
    path = "/api/v1/servers/{server}/modpacks", operation_id = "searchMyServerModpacks",
    tag = "modpacks",
    params(
        ("server" = String, Path, description = "The server's UUID or short id"),
        ("provider" = inline(ModpackProvider), Query),
        ("query" = Option<String>, Query),
        ("page" = Option<u64>, Query, description = "20 to a page"),
    ),
    responses(
        (status = 200, body = ModpackPage),
        (status = 403),
        (status = 404),
        (status = 409, description = "The server can't be used, or CurseForge has no API key"),
        (status = 502, description = "The site couldn't be reached")
    )
)]
pub async fn index(access: ClientServer, Query(search): Query<ModpackSearch>) -> laravel::Result<Json<ModpackPage>> {
    access.authorize(Permission::FileRead)?;
    supported(&access)?;
    let query = search.query.as_deref().map(str::trim).unwrap_or_default();

    Ok(Json(modpacks::search(search.provider, query, search.page).await?))
}
