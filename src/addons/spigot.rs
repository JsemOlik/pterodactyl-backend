//! SpigotMC has no API of its own for this; <https://spiget.org> mirrors it. Spiget only keeps each plugin's latest
//! file, and none for paid plugins or ones hosted elsewhere.

use std::sync::LazyLock;

use laravel::time::Timestamp;
use regex::Regex;
use serde::Deserialize;

use super::{
    Addon, AddonChannel, AddonFile, AddonPage, AddonProvider, AddonVersion, PER_PAGE, fetch, missing, request,
};

const API: &str = "https://api.spiget.org/v2";
const SITE: &str = "SpigotMC";
const FIELDS: &str = "id,name,tag,external,premium,file,testedVersions,downloads,updateDate,icon,version";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Resource {
    id: u64,
    name: String,
    #[serde(default)]
    tag: String,
    #[serde(default)]
    external: bool,
    #[serde(default)]
    premium: bool,
    file: Option<File>,
    #[serde(default)]
    tested_versions: Vec<String>,
    #[serde(default)]
    downloads: u64,
    update_date: Option<i64>,
    icon: Option<Icon>,
    version: Option<Version>,
}

#[derive(Deserialize)]
struct File {
    #[serde(rename = "type")]
    kind: Option<String>,
}

#[derive(Deserialize)]
struct Icon {
    url: Option<String>,
}

#[derive(Deserialize)]
struct Version {
    id: u64,
    name: Option<String>,
}

impl Resource {
    fn is_jar(&self) -> bool {
        let kind = self.file.as_ref().and_then(|file| file.kind.as_deref());
        !self.external && !self.premium && kind == Some(".jar")
    }

    fn updated_at(&self) -> Option<Timestamp> {
        Timestamp::from_second(self.update_date?).ok()
    }
}

impl From<Resource> for Addon {
    fn from(resource: Resource) -> Self {
        Self {
            provider: AddonProvider::Spigot,
            project_id: resource.id.to_string(),
            installable: resource.is_jar(),
            updated_at: resource.updated_at(),
            icon_url: resource
                .icon
                .and_then(|icon| icon.url)
                .filter(|path| path.starts_with("data/"))
                .map(|path| format!("https://www.spigotmc.org/{path}")),
            name: resource.name,
            summary: resource.tag,
            author: None,
            page_url: format!("https://www.spigotmc.org/resources/{}/", resource.id),
            downloads: resource.downloads,
        }
    }
}

pub async fn search(query: &str, page: u64) -> laravel::Result<AddonPage> {
    let url = if query.is_empty() {
        format!("{API}/resources/free")
    } else {
        // Part of the path, so a slash in it can't stay one.
        let query = percent_encoding::utf8_percent_encode(query, percent_encoding::NON_ALPHANUMERIC);
        format!("{API}/search/resources/{query}")
    };
    let resources: Vec<Resource> = fetch(
        SITE,
        request(&url).query([
            ("size", PER_PAGE.to_string()),
            ("page", page.to_string()),
            ("sort", "-downloads".to_owned()),
            ("fields", FIELDS.to_owned()),
        ]),
    )
    .await?
    // It answers 404 when nothing matches.
    .unwrap_or_default();

    Ok(AddonPage {
        page,
        has_more: resources.len() as u64 == PER_PAGE,
        data: resources.into_iter().map(Addon::from).collect(),
    })
}

async fn resource(id: &str) -> laravel::Result<Resource> {
    fetch(
        SITE,
        request(&format!("{API}/resources/{id}")).query([("fields", FIELDS)]),
    )
    .await?
    .ok_or_else(missing)
}

pub async fn project(id: &str) -> laravel::Result<Addon> {
    Ok(resource(id).await?.into())
}

/// The latest version, the only one Spiget has the file of.
pub async fn versions(id: &str) -> laravel::Result<Vec<AddonVersion>> {
    let resource = resource(id).await?;
    let latest: Version = fetch(SITE, request(&format!("{API}/resources/{id}/versions/latest")))
        .await?
        .or(resource.version.as_ref().map(|version| Version {
            id: version.id,
            name: None,
        }))
        .ok_or_else(missing)?;
    let file = resource.is_jar().then(|| AddonFile {
        name: file_name(&resource.name, resource.id),
        size: None,
        url: format!("https://cdn.spiget.org/file/spiget-resources/{id}.jar"),
    });

    Ok(vec![AddonVersion {
        id: latest.id.to_string(),
        name: latest.name.unwrap_or_else(|| latest.id.to_string()),
        channel: AddonChannel::Release,
        published_at: resource.updated_at(),
        game_versions: resource.tested_versions,
        file,
        dependencies: Vec::new(),
    }])
}

/// Spiget's files are named after the id, so this makes a readable one: `LuckPerms.jar`. Titles often have more than the
/// plugin's name, like `[1.8 - 1.21] BetterPrefix | PlaceholderAPI`.
fn file_name(title: &str, id: u64) -> String {
    static EXTRAS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[[^\]]*\]|\([^)]*\)").expect("a valid pattern"));

    let title = EXTRAS.replace_all(title, "|").replace(" - ", "|");
    let name: String = title
        .split(['|', '–', '—', ':', '•'])
        .find(|part| part.chars().any(|c| c.is_ascii_alphanumeric()))
        .unwrap_or_default()
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(48)
        .collect();

    if name.is_empty() {
        format!("spigot-{id}.jar")
    } else {
        format!("{name}.jar")
    }
}

#[cfg(test)]
mod tests {
    use super::file_name;

    #[test]
    fn files_are_named_after_the_plugin() {
        assert_eq!(file_name("LuckPerms", 1), "LuckPerms.jar");
        assert_eq!(file_name("⚡ Better Prefix | PlaceholderAPI", 1), "BetterPrefix.jar");
        assert_eq!(file_name("[1.8 - 1.21] Vault", 1), "Vault.jar");
        assert_eq!(file_name("插件", 7), "spigot-7.jar");
    }
}
