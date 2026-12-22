use laravel::prelude::*;
use laravel::str::Uuid;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::{address, supported};
use crate::http::server_access::ClientServer;
use crate::minecraft;
use crate::permissions::Permission;
use crate::wings::files;

/// The lists are small; this is far more than thousands of players take.
const MAX_FILE: u64 = 4 * 1024 * 1024;
const MAX_KNOWN: usize = 500;

/// Who's playing right now.
#[derive(Serialize, ToSchema)]
pub struct OnlinePlayers {
    pub online: u32,
    pub max: u32,
    /// Names the server gives out. It gives at most 12, and none when it hides its players, so there can be fewer than
    /// `online`.
    pub names: Vec<String>,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct ListedPlayer {
    pub uuid: Option<Uuid>,
    pub name: String,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct Operator {
    pub uuid: Option<Uuid>,
    pub name: String,
    /// 1 to 4, where 4 may do everything.
    #[serde(default)]
    pub level: u8,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct BannedPlayer {
    pub uuid: Option<Uuid>,
    pub name: String,
    pub reason: Option<String>,
    /// Who banned them, like `Server` or a player's name.
    pub source: Option<String>,
    /// When it ends, as the game writes it, or `forever`.
    pub expires: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct PlayerLists {
    /// Empty when the server doesn't answer, usually because it isn't running.
    pub online: Option<OnlinePlayers>,
    /// Whether only players on the whitelist may join.
    pub whitelist_enabled: bool,
    pub whitelist: Vec<ListedPlayer>,
    pub operators: Vec<Operator>,
    pub banned: Vec<BannedPlayer>,
    /// Names of players who joined before, latest first.
    pub known: Vec<String>,
}

/// Who's online, whitelisted, an operator or banned. The lists come from the game's own files, so they're there while
/// the server is off too. Bans kept by a plugin aren't in them.
#[utoipa::path(
    get,
    path = "/api/v1/servers/{server}/players/lists", operation_id = "getMyServerPlayerLists",
    tag = "servers",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    responses(
        (status = 200, body = PlayerLists),
        (status = 403),
        (status = 404, description = "No such server, or it doesn't run Minecraft: Java Edition"),
        (status = 409),
        (status = 502)
    )
)]
pub async fn show(access: ClientServer) -> laravel::Result<Json<PlayerLists>> {
    access.authorize(Permission::ControlConsole)?;
    supported(&access)?;

    // Wings fails on files that aren't there, so only the ones that are get read.
    let root = files::list(&access.node, &access.server, "/")
        .await
        .map_err(|error| files::error(&access.node, &access.server, error))?;
    let read = async |name: &str| {
        if !root.iter().any(|file| file.file && file.name == name) {
            return Ok(Vec::new());
        }
        files::contents(&access.node, &access.server, &format!("/{name}"), MAX_FILE)
            .await
            .map(Option::unwrap_or_default)
            .map_err(|error| files::error(&access.node, &access.server, error))
    };
    let (properties, whitelist, operators, banned, known, online) = tokio::join!(
        read("server.properties"),
        read("whitelist.json"),
        read("ops.json"),
        read("banned-players.json"),
        read("usercache.json"),
        online(&access),
    );
    let mut known: Vec<String> = entries::<ListedPlayer>(&known?)
        .into_iter()
        .map(|player| player.name)
        .collect();
    known.truncate(MAX_KNOWN);

    Ok(Json(PlayerLists {
        online: online?,
        whitelist_enabled: whitelist_enabled(&String::from_utf8_lossy(&properties?)),
        whitelist: entries(&whitelist?),
        operators: entries(&operators?),
        banned: entries(&banned?),
        known,
    }))
}

async fn online(access: &ClientServer) -> laravel::Result<Option<OnlinePlayers>> {
    let (host, port) = address(access).await?;

    Ok(minecraft::status(&host, port).await.ok().map(|status| OnlinePlayers {
        online: status.count.online,
        max: status.count.max,
        names: status.names,
    }))
}

/// The entries of one of the game's lists. One that can't be read, like a file being written right now, is left out.
fn entries<T: DeserializeOwned>(json: &[u8]) -> Vec<T> {
    serde_json::from_slice::<Vec<serde_json::Value>>(json)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|entry| serde_json::from_value(entry).ok())
        .collect()
}

fn whitelist_enabled(properties: &str) -> bool {
    properties
        .lines()
        .filter_map(|line| line.split_once('='))
        .any(|(key, value)| key.trim() == "white-list" && value.trim() == "true")
}
