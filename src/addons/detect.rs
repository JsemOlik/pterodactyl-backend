//! Works out what a server runs from the files its software leaves behind, so nobody has to say. The egg can't tell:
//! its name is free text, and a server's jar is often swapped by hand.

use std::sync::LazyLock;

use laravel::http::client;
use regex::Regex;

use super::AddonLoader;
use crate::models::{Node, Server};
use crate::wings::files::{self, FileObject};

#[derive(Debug, Default)]
pub struct Detected {
    pub loader: Option<AddonLoader>,
    pub game_version: Option<String>,
}

static GAME_VERSION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\d{1,2}\.\d{1,2}(\.\d{1,2})?$").expect("a valid pattern"));
static HISTORY_VERSION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\(MC: ([\d.]+)\)").expect("a valid pattern"));

/// The egg variables that hold the game's version, on Pterodactyl's own eggs.
const VERSION_VARIABLES: [&str; 3] = ["MINECRAFT_VERSION", "MC_VERSION", "VANILLA_VERSION"];

/// Looks at the server's files. `server` needs its variables loaded.
pub async fn detect(node: &Node, server: &Server) -> Result<Detected, client::Error> {
    let root = files::list(node, server, "/").await?;
    let has = |name: &str| root.iter().any(|file| file.name == name);

    let history = if has("version_history.json") {
        files::contents(node, server, "/version_history.json", 64 * 1024)
            .await?
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
    } else {
        None
    };
    // Wings fails on a folder that isn't there, so each one is looked for in its parent first.
    let libraries = if has("libraries") {
        files::list(node, server, "/libraries").await?
    } else {
        Vec::new()
    };
    let net = if contains(&libraries, "net") {
        files::list(node, server, "/libraries/net").await?
    } else {
        Vec::new()
    };

    // Paper's own settings, next to the `spigot.yml` it also has. Its version history isn't always there.
    let paper_config = history.is_none() && has("config") && {
        let config = files::list(node, server, "/config").await?;
        config.iter().any(|file| file.name == "paper-global.yml")
    };
    let mut game_version = history
        .as_deref()
        .and_then(|history| HISTORY_VERSION.captures(history))
        .map(|found| found[1].to_owned());
    let versions = if game_version.is_none() && has("versions") {
        files::list(node, server, "/versions").await?
    } else {
        Vec::new()
    };

    let loader = if has("velocity.toml") {
        Some(AddonLoader::Velocity)
    } else if has("waterfall.yml") {
        Some(AddonLoader::Waterfall)
    } else if has("modules.yml") {
        Some(AddonLoader::Bungeecord)
    } else if has("purpur.yml") {
        Some(AddonLoader::Purpur)
    } else if let Some(history) = &history {
        Some(if history.contains("Folia") {
            AddonLoader::Folia
        } else {
            AddonLoader::Paper
        })
    } else if paper_config {
        Some(if runs_folia(node, server, &versions).await? {
            AddonLoader::Folia
        } else {
            AddonLoader::Paper
        })
    } else if has("paper.yml") {
        Some(AddonLoader::Paper)
    } else if has("spigot.yml") || has("bukkit.yml") {
        Some(AddonLoader::Spigot)
    } else if has("quilt-server-launch.jar") || has(".quilt") {
        Some(AddonLoader::Quilt)
    } else if has("fabric-server-launch.jar") || has("fabric-server-launcher.properties") || has(".fabric") {
        Some(AddonLoader::Fabric)
    } else if contains(&net, "neoforged") {
        Some(AddonLoader::Neoforge)
    } else if contains(&net, "minecraftforge") {
        Some(AddonLoader::Forge)
    } else {
        None
    };
    if loader.is_some_and(AddonLoader::is_proxy) {
        return Ok(Detected {
            loader,
            game_version: None,
        });
    }

    if game_version.is_none() {
        game_version = newest_version(&versions);
    }
    if game_version.is_none() && contains(&net, "minecraft") {
        // Forge and NeoForge keep the game in `libraries/net/minecraft/server/<version>`, with a build date after it.
        let minecraft = files::list(node, server, "/libraries/net/minecraft").await?;
        if contains(&minecraft, "server") {
            game_version = newest_version(&files::list(node, server, "/libraries/net/minecraft/server").await?);
        }
    }
    let game_version = game_version.or_else(|| version_variable(server));

    Ok(Detected { loader, game_version })
}

fn contains(files: &[FileObject], name: &str) -> bool {
    files.iter().any(|file| file.directory && file.name == name)
}

/// Folia has the same files as Paper, except for its jar: `versions/1.21.8/folia-1.21.8.jar`.
async fn runs_folia(node: &Node, server: &Server, versions: &[FileObject]) -> Result<bool, client::Error> {
    let Some(version) = newest_version(versions).filter(|version| contains(versions, version)) else {
        return Ok(false);
    };
    let jars = files::list(node, server, &format!("/versions/{version}")).await?;

    Ok(jars.iter().any(|file| file.name.starts_with("folia-")))
}

/// The version named by the folder that changed last. Updating a server leaves the old version's folder behind.
fn newest_version(folders: &[FileObject]) -> Option<String> {
    folders
        .iter()
        .filter(|folder| folder.directory)
        .filter_map(|folder| {
            let version = folder.name.split('-').next()?;
            GAME_VERSION.is_match(version).then_some((&folder.modified, version))
        })
        .max()
        .map(|(_, version)| version.to_owned())
}

/// The version the egg installs, unless it's something like `latest`.
fn version_variable(server: &Server) -> Option<String> {
    let variable = server
        .egg
        .variables
        .iter()
        .find(|variable| VERSION_VARIABLES.contains(&variable.env_variable.as_str()))?;
    let value = server
        .variables
        .iter()
        .find(|value| value.variable_id == variable.id)
        .map_or(variable.default_value.as_str(), |value| value.value.as_str());

    GAME_VERSION.is_match(value).then(|| value.to_owned())
}
