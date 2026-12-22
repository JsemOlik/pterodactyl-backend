//! Modpacks for Minecraft servers. Packs come with start scripts and installers of their own, all different, so none of
//! that is used: each site's module works out what a pack is made of (a [`Plan`]), and [`script`] turns any plan into
//! the same kind of install.

mod archive;
mod curseforge;
mod ftb;
mod modrinth;
pub mod script;

use laravel::cache;
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::addons::curseforge::working_url as curseforge_url;
use crate::addons::{Addon, AddonChannel, AddonLoader, AddonPage, cache_key};

/// A site that publishes modpacks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ModpackProvider {
    Modrinth,
    Curseforge,
    /// Feed the Beast.
    Ftb,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct Modpack {
    pub provider: ModpackProvider,
    pub project_id: String,
    pub name: String,
    pub summary: String,
    pub author: Option<String>,
    pub icon_url: Option<String>,
    /// Its page on the provider's site.
    pub page_url: String,
    pub downloads: u64,
    #[schema(value_type = Option<String>, format = DateTime)]
    pub updated_at: Option<Timestamp>,
}

impl Modpack {
    fn from_addon(provider: ModpackProvider, addon: Addon) -> Self {
        Self {
            provider,
            project_id: addon.project_id,
            name: addon.name,
            summary: addon.summary,
            author: addon.author,
            icon_url: addon.icon_url,
            page_url: addon.page_url,
            downloads: addon.downloads,
            updated_at: addon.updated_at,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct ModpackPage {
    pub data: Vec<Modpack>,
    pub page: u64,
    /// Whether there's another page after this one.
    pub has_more: bool,
}

impl ModpackPage {
    fn from_addons(provider: ModpackProvider, page: AddonPage) -> Self {
        Self {
            data: page
                .data
                .into_iter()
                .map(|addon| Modpack::from_addon(provider, addon))
                .collect(),
            page: page.page,
            has_more: page.has_more,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct ModpackVersion {
    pub id: String,
    pub name: String,
    pub channel: AddonChannel,
    #[schema(value_type = Option<String>, format = DateTime)]
    pub published_at: Option<Timestamp>,
    pub game_versions: Vec<String>,
    /// The memory it should have, in MiB, when the site says.
    pub memory: Option<u64>,
}

/// A mod that has to be added by hand, since its author only allows downloads from the site itself.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct MissingMod {
    pub name: String,
    pub page_url: String,
}

/// What a pack's server is made of.
#[derive(Debug)]
pub struct Plan {
    pub game_version: String,
    pub loader: AddonLoader,
    pub loader_version: String,
    /// The Java version the site asks for, when it does.
    pub java: Option<u32>,
    pub files: Vec<PlanFile>,
    /// Unpacked over the files, in order.
    pub archive: Option<PlanArchive>,
    pub missing: Vec<MissingMod>,
}

#[derive(Debug, PartialEq)]
pub struct PlanFile {
    /// From the server's root, checked by [`safe_path`].
    pub path: String,
    pub url: String,
    pub sha1: Option<String>,
}

#[derive(Debug, PartialEq)]
pub struct PlanArchive {
    pub url: String,
    pub sha1: Option<String>,
    /// The folders in it whose contents go in the server's root. An empty name is the whole archive.
    pub folders: Vec<String>,
}

impl Plan {
    /// The Java version the pack runs on, out of the ones there are images for.
    pub fn java(&self) -> u32 {
        match self.java {
            Some(16) => 17,
            Some(java @ (8 | 11 | 17 | 21 | 25)) => java,
            _ => java_for(&self.game_version),
        }
    }
}

/// What Mojang ships the game version with.
fn java_for(game_version: &str) -> u32 {
    let mut parts = game_version.split('.').map(|part| part.parse().unwrap_or(0));
    let (major, minor, patch): (u32, u32, u32) = (
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
    );
    match (major, minor, patch) {
        (1, ..=16, _) => 8,
        (1, 17..=19, _) | (1, 20, ..=4) => 17,
        (1, _, _) => 21,
        _ => 25,
    }
}

/// Packs matching `query`, or the most popular ones without it. Pages start at 1.
pub async fn search(provider: ModpackProvider, query: &str, page: u64) -> laravel::Result<ModpackPage> {
    let key = cache_key(&("modpacks", provider, query, page))?;

    cache::remember(&key, 5.minutes(), async || match provider {
        ModpackProvider::Modrinth => modrinth::search(query, page).await,
        ModpackProvider::Curseforge => curseforge::search(query, page).await,
        ModpackProvider::Ftb => ftb::search(query, page).await,
    })
    .await
}

pub async fn project(provider: ModpackProvider, project: &str) -> laravel::Result<Modpack> {
    check_id(provider, project)?;
    let key = cache_key(&("modpack", provider, project))?;

    cache::remember(&key, 5.minutes(), async || match provider {
        ModpackProvider::Modrinth => modrinth::project(project).await,
        ModpackProvider::Curseforge => curseforge::project(project).await,
        ModpackProvider::Ftb => ftb::project(project).await,
    })
    .await
}

/// A pack's versions, newest first.
pub async fn versions(provider: ModpackProvider, project: &str) -> laravel::Result<Vec<ModpackVersion>> {
    check_id(provider, project)?;
    let key = cache_key(&("modpack-versions", provider, project))?;

    cache::remember(&key, 5.minutes(), async || match provider {
        ModpackProvider::Modrinth => modrinth::versions(project).await,
        ModpackProvider::Curseforge => curseforge::versions(project).await,
        ModpackProvider::Ftb => ftb::versions(project).await,
    })
    .await
}

/// Works out what a version of a pack is made of.
pub async fn plan(provider: ModpackProvider, project: &str, version: &str) -> laravel::Result<Plan> {
    check_id(provider, project)?;
    check_id(provider, version)?;
    let plan = match provider {
        ModpackProvider::Modrinth => modrinth::plan(project, version).await,
        ModpackProvider::Curseforge => curseforge::plan(project, version).await,
        ModpackProvider::Ftb => ftb::plan(project, version).await,
    }?;

    // These end up in download addresses and in a script.
    for version in [&plan.game_version, &plan.loader_version] {
        let plain = version
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-_+".contains(&b));
        if version.is_empty() || version.len() > 64 || !plain || version.contains("..") {
            return Err(unreadable("its Minecraft or loader version makes no sense"));
        }
    }

    Ok(plan)
}

/// Ids go into the site's API URLs, so anything but a plain id is refused.
fn check_id(provider: ModpackProvider, id: &str) -> laravel::Result<()> {
    let plain = match provider {
        ModpackProvider::Modrinth => id.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b)),
        _ => id.bytes().all(|b| b.is_ascii_digit()),
    };
    if plain && !id.is_empty() && id.len() <= 64 {
        Ok(())
    } else {
        Err(laravel::abort(404))
    }
}

fn unreadable(why: &str) -> laravel::Error {
    laravel::abort_with(422, format!("The panel can't install this version: {why}."))
}

/// The loader called `name` by any of the sites, if servers can run it.
fn loader(name: &str) -> Option<AddonLoader> {
    Some(match name {
        "forge" => AddonLoader::Forge,
        "neoforge" => AddonLoader::Neoforge,
        "fabric" | "fabric-loader" => AddonLoader::Fabric,
        "quilt" | "quilt-loader" => AddonLoader::Quilt,
        _ => return None,
    })
}

/// The path without a leading `./`, or `None` when it could end up outside the server or break the script it goes in.
fn safe_path(path: &str) -> Option<String> {
    if path.contains(['\\', '"']) || path.chars().any(char::is_control) || path.len() > 1000 {
        return None;
    }
    let parts: Vec<&str> = path
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    if parts.is_empty() || parts.contains(&"..") || path.starts_with('/') {
        return None;
    }

    Some(parts.join("/"))
}

/// The address as the script can use it, when it's one of the `hosts` packs may load files from.
fn safe_url(url: &str, hosts: &[&str]) -> Option<String> {
    let url = url::Url::parse(url).ok()?;
    let host = url.host_str()?;
    let trusted = url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && hosts.contains(&host);

    // Mods like to have brackets in their names, which some hosts refuse as they are.
    trusted.then(|| {
        curseforge_url(url.as_str())
            .replace('"', "%22")
            .replace('[', "%5B")
            .replace(']', "%5D")
    })
}

fn sha1(hash: &str) -> Option<String> {
    (hash.len() == 40 && hash.bytes().all(|b| b.is_ascii_hexdigit())).then(|| hash.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn java_follows_the_game() {
        for (game, java) in [
            ("1.7.10", 8),
            ("1.12.2", 8),
            ("1.16.5", 8),
            ("1.17.1", 17),
            ("1.20.1", 17),
            ("1.20.4", 17),
            ("1.20.6", 21),
            ("1.21.1", 21),
            ("26.1", 25),
        ] {
            assert_eq!(java_for(game), java, "{game}");
        }
    }

    #[test]
    fn paths_stay_in_the_server() {
        assert_eq!(safe_path("./config//a b.toml").as_deref(), Some("config/a b.toml"));
        for path in ["", ".", "../a", "a/../../b", "/etc/passwd", "a\\b", "a\"b", "a\nb"] {
            assert_eq!(safe_path(path), None, "{path}");
        }
    }

    #[test]
    fn files_only_come_from_known_hosts() {
        let hosts = ["cdn.modrinth.com"];
        assert_eq!(
            safe_url("https://cdn.modrinth.com/[1.20] a.jar", &hosts).as_deref(),
            Some("https://cdn.modrinth.com/%5B1.20%5D%20a.jar")
        );
        for url in [
            "http://cdn.modrinth.com/a.jar",
            "https://cdn.modrinth.com:444/a.jar",
            "https://me@cdn.modrinth.com/a.jar",
            "https://127.0.0.1/a.jar",
            "file:///etc/passwd",
        ] {
            assert_eq!(safe_url(url, &hosts), None, "{url}");
        }
    }
}
