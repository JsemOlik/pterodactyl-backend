//! Plugins and mods for Minecraft servers, from the sites that publish them. Each site has a module that turns its API
//! into the types here, and the panel never installs from anywhere but the site's own file host.

pub(crate) mod curseforge;
pub mod detect;
mod hangar;
pub(crate) mod modrinth;
mod spigot;

use laravel::cache;
use laravel::http::client::{self, PendingRequest};
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use utoipa::ToSchema;

use crate::settings::Settings;

pub const PER_PAGE: u64 = 20;

pub(crate) const USER_AGENT: &str = concat!("pterodactyl-panel/", env!("CARGO_PKG_VERSION"));

/// How many versions of a project are offered.
pub(crate) const MAX_VERSIONS: usize = 50;

/// A site that publishes plugins or mods.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AddonProvider {
    Modrinth,
    Curseforge,
    /// PaperMC's own plugin site.
    Hangar,
    /// SpigotMC, through the Spiget API. Only each plugin's latest file can be installed.
    Spigot,
}

/// What a server runs plugins or mods with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AddonLoader {
    Paper,
    Purpur,
    Folia,
    Spigot,
    Velocity,
    Waterfall,
    Bungeecord,
    Fabric,
    Quilt,
    Forge,
    Neoforge,
}

/// The server's folder the files go in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AddonFolder {
    Plugins,
    Mods,
}

impl AddonFolder {
    pub fn name(self) -> &'static str {
        match self {
            Self::Plugins => "plugins",
            Self::Mods => "mods",
        }
    }
}

impl AddonLoader {
    pub const ALL: [Self; 11] = [
        Self::Paper,
        Self::Purpur,
        Self::Folia,
        Self::Spigot,
        Self::Fabric,
        Self::Quilt,
        Self::Forge,
        Self::Neoforge,
        Self::Velocity,
        Self::Waterfall,
        Self::Bungeecord,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Paper => "Paper",
            Self::Purpur => "Purpur",
            Self::Folia => "Folia",
            Self::Spigot => "Spigot",
            Self::Velocity => "Velocity",
            Self::Waterfall => "Waterfall",
            Self::Bungeecord => "BungeeCord",
            Self::Fabric => "Fabric",
            Self::Quilt => "Quilt",
            Self::Forge => "Forge",
            Self::Neoforge => "NeoForge",
        }
    }

    pub fn folder(self) -> AddonFolder {
        match self {
            Self::Fabric | Self::Quilt | Self::Forge | Self::Neoforge => AddonFolder::Mods,
            _ => AddonFolder::Plugins,
        }
    }

    /// Proxies take players of any game version, so their plugins aren't made for one.
    pub fn is_proxy(self) -> bool {
        matches!(self, Self::Velocity | Self::Waterfall | Self::Bungeecord)
    }

    /// The sites with something for this loader.
    pub fn providers(self) -> &'static [AddonProvider] {
        use AddonProvider::*;
        match self {
            Self::Paper | Self::Purpur => &[Modrinth, Hangar, Curseforge, Spigot],
            Self::Spigot => &[Modrinth, Curseforge, Spigot],
            Self::Folia | Self::Velocity => &[Modrinth, Hangar],
            Self::Waterfall => &[Modrinth, Hangar, Spigot],
            Self::Bungeecord => &[Modrinth, Spigot],
            Self::Fabric | Self::Quilt | Self::Forge | Self::Neoforge => &[Modrinth, Curseforge],
        }
    }
}

/// A plugin or mod.
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct Addon {
    pub provider: AddonProvider,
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
    /// Whether the panel can install it. Paid ones, and ones hosted elsewhere, can only be opened.
    pub installable: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct AddonPage {
    pub data: Vec<Addon>,
    pub page: u64,
    /// Whether there's another page after this one.
    pub has_more: bool,
}

/// Most stable first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AddonChannel {
    Release,
    Beta,
    Alpha,
}

/// Another project a version needs to run.
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct AddonDependency {
    /// Empty when it isn't on the same site.
    pub project_id: Option<String>,
    pub name: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct AddonVersion {
    pub id: String,
    pub name: String,
    pub channel: AddonChannel,
    #[schema(value_type = Option<String>, format = DateTime)]
    pub published_at: Option<Timestamp>,
    pub game_versions: Vec<String>,
    /// The file, when the panel may download it. Some authors only allow downloads from the site itself.
    pub file: Option<AddonFile>,
    /// The projects it can't run without.
    pub dependencies: Vec<AddonDependency>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct AddonFile {
    pub name: String,
    pub size: Option<u64>,
    pub url: String,
}

/// What to look for. `game_version` is left out for any version, and always for proxies.
#[derive(Clone, Debug)]
pub struct Target {
    pub loader: AddonLoader,
    pub game_version: Option<String>,
}

impl Target {
    pub fn new(loader: AddonLoader, game_version: Option<String>) -> Self {
        Self {
            loader,
            game_version: game_version.filter(|version| !version.is_empty() && !loader.is_proxy()),
        }
    }
}

/// Projects matching `query`, or the most downloaded ones without it. Pages start at 1.
pub async fn search(provider: AddonProvider, target: &Target, query: &str, page: u64) -> laravel::Result<AddonPage> {
    supports(provider, target.loader)?;
    let key = cache_key(&("search", provider, target.loader, &target.game_version, query, page))?;

    cache::remember(&key, 5.minutes(), async || match provider {
        AddonProvider::Modrinth => modrinth::search(target, query, page).await,
        AddonProvider::Curseforge => curseforge::search(target, query, page).await,
        AddonProvider::Hangar => hangar::search(target, query, page).await,
        AddonProvider::Spigot => spigot::search(query, page).await,
    })
    .await
}

/// A project's versions for the target, newest first.
pub async fn versions(provider: AddonProvider, target: &Target, project: &str) -> laravel::Result<Vec<AddonVersion>> {
    supports(provider, target.loader)?;
    check_id(provider, project)?;
    let key = cache_key(&("versions", provider, target.loader, &target.game_version, project))?;

    cache::remember(&key, 5.minutes(), async || {
        let mut versions = match provider {
            AddonProvider::Modrinth => modrinth::versions(target, project).await,
            AddonProvider::Curseforge => curseforge::versions(target, project).await,
            AddonProvider::Hangar => hangar::versions(target, project).await,
            AddonProvider::Spigot => spigot::versions(project).await,
        }?;
        versions.truncate(MAX_VERSIONS);
        for version in &mut versions {
            version.file = version.file.take().filter(|file| is_safe(provider, file));
        }
        Ok(versions)
    })
    .await
}

pub async fn project(provider: AddonProvider, project: &str) -> laravel::Result<Addon> {
    check_id(provider, project)?;
    let key = cache_key(&("project", provider, project))?;

    cache::remember(&key, 5.minutes(), async || match provider {
        AddonProvider::Modrinth => modrinth::project(project).await,
        AddonProvider::Curseforge => curseforge::project(project).await,
        AddonProvider::Hangar => hangar::project(project).await,
        AddonProvider::Spigot => spigot::project(project).await,
    })
    .await
}

/// The version to install when nobody picked one: the newest release, or the newest of any kind.
pub fn recommended(versions: &[AddonVersion]) -> Option<&AddonVersion> {
    let installable = || versions.iter().filter(|version| version.file.is_some());

    installable()
        .find(|version| version.channel == AddonChannel::Release)
        .or_else(|| installable().next())
}

/// Minecraft's releases, newest first. Empty when Modrinth, which lists them, can't be reached.
pub async fn game_versions() -> Vec<String> {
    cache::remember("addons:game-versions", 6.hours(), modrinth::game_versions)
        .await
        .unwrap_or_default()
}

/// The admin's CurseForge key, which its API needs.
pub async fn curseforge_key() -> laravel::Result<Option<String>> {
    Settings::load()
        .await?
        .integrations
        .curseforge_key
        .as_deref()
        .map(laravel::crypt::decrypt_string)
        .transpose()
}

pub use curseforge::check_key as check_curseforge_key;

fn supports(provider: AddonProvider, loader: AddonLoader) -> laravel::Result<()> {
    if loader.providers().contains(&provider) {
        Ok(())
    } else {
        Err(laravel::abort_with(
            422,
            "That site has nothing for this kind of server.",
        ))
    }
}

/// Project ids go into the site's API URLs, so anything but a plain id is refused.
fn check_id(provider: AddonProvider, id: &str) -> laravel::Result<()> {
    let plain = match provider {
        AddonProvider::Modrinth => id.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b)),
        _ => id.bytes().all(|b| b.is_ascii_digit()),
    };
    if plain && !id.is_empty() && id.len() <= 64 {
        Ok(())
    } else {
        Err(laravel::abort(404))
    }
}

/// Whether a file is a jar with a plain name, on the provider's own file host.
fn is_safe(provider: AddonProvider, file: &AddonFile) -> bool {
    let Ok(url) = url::Url::parse(&file.url) else {
        return false;
    };
    let host = url.host_str().unwrap_or_default();
    let trusted = match provider {
        AddonProvider::Modrinth => host == "cdn.modrinth.com",
        AddonProvider::Curseforge => host == "edge.forgecdn.net" || host == "mediafilez.forgecdn.net",
        AddonProvider::Hangar => host == "hangarcdn.papermc.io",
        AddonProvider::Spigot => host == "cdn.spiget.org",
    };

    trusted
        && url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && is_jar_name(&file.name)
}

/// A file name that stays in its folder and ends in `.jar`.
pub fn is_jar_name(name: &str) -> bool {
    name.len() > 4
        && name.len() <= 255
        && name.to_ascii_lowercase().ends_with(".jar")
        && !name.starts_with('.')
        && !name.contains(['/', '\\'])
        && !name.chars().any(char::is_control)
}

pub(crate) fn cache_key(parts: &impl Serialize) -> laravel::Result<String> {
    Ok(format!(
        "addons:{}",
        hex::encode(Sha256::digest(serde_json::to_vec(parts)?))
    ))
}

/// A `GET` request to a provider's API.
pub(crate) fn request(url: &str) -> PendingRequest {
    prepare(client::get(url))
}

fn prepare(request: PendingRequest) -> PendingRequest {
    request
        .accept_json()
        .header("user-agent", USER_AGENT)
        .timeout(10.seconds())
}

/// Sends the request and reads the answer. `None` when the provider has no such thing.
pub(crate) async fn fetch<T: DeserializeOwned>(site: &str, request: PendingRequest) -> laravel::Result<Option<T>> {
    let response = request.await.map_err(|error| {
        tracing::warn!(site, %error, "couldn't reach an add-on site");
        laravel::abort_with(502, format!("Couldn't reach {site}. Try again in a moment."))
    })?;

    match response.status().as_u16() {
        404 => return Ok(None),
        429 => {
            return Err(laravel::abort_with(
                502,
                format!("{site} is getting too many requests from this panel. Try again in a minute."),
            ));
        }
        _ if !response.successful() => {
            return Err(laravel::abort_with(
                502,
                format!("{site} answered with {}. Try again in a moment.", response.status()),
            ));
        }
        _ => {}
    }

    response.json().map(Some).map_err(|error| {
        tracing::warn!(site, %error, "couldn't read an add-on site's answer");
        laravel::abort_with(502, format!("{site} sent an answer this panel can't read."))
    })
}

pub(crate) fn missing() -> laravel::Error {
    laravel::abort_with(404, "That project isn't on the site any more.")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str, url: &str) -> AddonFile {
        AddonFile {
            name: name.to_owned(),
            size: None,
            url: url.to_owned(),
        }
    }

    #[test]
    fn only_jars_on_the_providers_own_host_are_safe() {
        let modrinth = AddonProvider::Modrinth;
        assert!(is_safe(
            modrinth,
            &file("a.jar", "https://cdn.modrinth.com/data/x/a.jar")
        ));

        for (name, url) in [
            ("a.jar", "http://cdn.modrinth.com/a.jar"),
            ("a.jar", "https://cdn.modrinth.com:8443/a.jar"),
            ("a.jar", "https://user@cdn.modrinth.com/a.jar"),
            ("a.jar", "https://cdn.modrinth.com.evil.example/a.jar"),
            ("a.jar", "https://hangarcdn.papermc.io/a.jar"),
            ("a.jar", "not a url"),
            ("../a.jar", "https://cdn.modrinth.com/a.jar"),
            ("a\\b.jar", "https://cdn.modrinth.com/a.jar"),
            ("a.zip", "https://cdn.modrinth.com/a.zip"),
            (".jar", "https://cdn.modrinth.com/a.jar"),
        ] {
            assert!(
                !is_safe(modrinth, &file(name, url)),
                "{name} at {url} should not be safe"
            );
        }
    }

    #[test]
    fn ids_cant_change_the_url() {
        assert!(check_id(AddonProvider::Modrinth, "fabric-api").is_ok());
        assert!(check_id(AddonProvider::Hangar, "31").is_ok());
        for id in ["", "../users", "a?b", "a/b", "a%2Fb"] {
            assert!(check_id(AddonProvider::Modrinth, id).is_err(), "{id}");
        }
        assert!(check_id(AddonProvider::Curseforge, "abc").is_err());
    }
}
