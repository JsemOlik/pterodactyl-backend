//! <https://docs.curseforge.com/rest-api/>. Every request needs the admin's API key.

use std::collections::{BTreeSet, HashMap};

use laravel::http::client::{self, PendingRequest};
use laravel::time::Timestamp;
use serde::Deserialize;

use super::{
    Addon, AddonChannel, AddonDependency, AddonFile, AddonFolder, AddonLoader, AddonPage, AddonProvider, AddonVersion,
    PER_PAGE, Target, curseforge_key, fetch, missing, prepare, request,
};

pub(crate) const API: &str = "https://api.curseforge.com/v1";
pub(crate) const SITE: &str = "CurseForge";
const MINECRAFT: &str = "432";
const BUKKIT_PLUGINS: &str = "5";
const MODS: &str = "6";
const REQUIRED: u8 = 3;

/// `ModLoaderType`. Plugins don't have one.
fn loader_type(loader: AddonLoader) -> Option<&'static str> {
    match loader {
        AddonLoader::Forge => Some("1"),
        AddonLoader::Fabric => Some("4"),
        AddonLoader::Quilt => Some("5"),
        AddonLoader::Neoforge => Some("6"),
        _ => None,
    }
}

#[derive(Deserialize)]
pub(crate) struct Answer<T> {
    pub data: T,
    pagination: Option<Pagination>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pagination {
    total_count: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Mod {
    id: u64,
    name: String,
    #[serde(default)]
    summary: String,
    links: Option<Links>,
    #[serde(default)]
    authors: Vec<Author>,
    logo: Option<Logo>,
    #[serde(default)]
    download_count: f64,
    date_modified: Option<Timestamp>,
    allow_mod_distribution: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Links {
    website_url: Option<String>,
}

#[derive(Deserialize)]
struct Author {
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Logo {
    thumbnail_url: Option<String>,
}

impl From<Mod> for Addon {
    fn from(project: Mod) -> Self {
        Self {
            provider: AddonProvider::Curseforge,
            page_url: project
                .links
                .and_then(|links| links.website_url)
                .filter(|url| url.starts_with("https://"))
                .unwrap_or_else(|| format!("https://www.curseforge.com/projects/{}", project.id)),
            project_id: project.id.to_string(),
            name: project.name,
            summary: project.summary,
            author: project.authors.into_iter().next().map(|author| author.name),
            icon_url: project
                .logo
                .and_then(|logo| logo.thumbnail_url)
                .filter(|url| !url.is_empty()),
            downloads: project.download_count.max(0.0) as u64,
            updated_at: project.date_modified,
            installable: project.allow_mod_distribution.unwrap_or(true),
        }
    }
}

pub(crate) async fn keyed(url: &str) -> laravel::Result<PendingRequest> {
    with_key(client::get(url)).await
}

/// The request with the admin's key.
pub(crate) async fn with_key(request: PendingRequest) -> laravel::Result<PendingRequest> {
    let key = curseforge_key().await?.ok_or_else(|| {
        laravel::abort_with(
            409,
            "CurseForge needs an API key. An administrator can add one in the panel's settings.",
        )
    })?;

    Ok(prepare(request).header("x-api-key", key))
}

/// Tries the key on a search, which is what it's for. Returns why CurseForge refused, or `None` when it works.
pub async fn check_key(key: &str) -> laravel::Result<Option<String>> {
    let response = request(&format!("{API}/mods/search"))
        .query([("gameId", MINECRAFT), ("pageSize", "1")])
        .header("x-api-key", key)
        .await
        .map_err(|_| {
            laravel::abort_with(
                502,
                "Couldn't reach CurseForge to check the key. Try again in a moment.",
            )
        })?;

    match response.status().as_u16() {
        status @ (401 | 403) => {
            let reason: String = response.text().trim().chars().take(200).collect();
            tracing::warn!(status, reason, "CurseForge refused an API key");
            // An unknown key gets told so. Anything else is about this server or what the key may do.
            Ok(Some(if reason.contains("API Key missing or invalid") {
                "CurseForge doesn't know this key. Copy the whole key from its console again. A key that was \
                 replaced stops working."
                    .to_owned()
            } else if reason.is_empty() {
                format!("CurseForge refused with {status} and no reason. It may be blocking this server's address.")
            } else {
                format!("CurseForge refused with {status}: {reason}")
            }))
        }
        _ if response.successful() => Ok(None),
        status => Err(laravel::abort_with(
            502,
            format!("CurseForge answered with {status} when checking the key. Try again in a moment."),
        )),
    }
}

pub async fn search(target: &Target, query: &str, page: u64) -> laravel::Result<AddonPage> {
    let class = match target.loader.folder() {
        AddonFolder::Mods => MODS,
        AddonFolder::Plugins => BUKKIT_PLUGINS,
    };
    let mut params = Vec::new();
    if let Some(version) = &target.game_version {
        params.push(("gameVersion", version.clone()));
    }
    if let Some(loader) = loader_type(target.loader) {
        params.push(("modLoaderType", loader.to_owned()));
    }

    search_class(class, params, query, page).await
}

/// The projects of a class, which is what CurseForge calls its kinds of projects.
pub(crate) async fn search_class(
    class: &str,
    mut params: Vec<(&'static str, String)>,
    query: &str,
    page: u64,
) -> laravel::Result<AddonPage> {
    let index = (page - 1) * PER_PAGE;
    params.extend([
        ("gameId", MINECRAFT.to_owned()),
        ("classId", class.to_owned()),
        ("index", index.to_string()),
        ("pageSize", PER_PAGE.to_string()),
        // By popularity.
        ("sortField", "2".to_owned()),
        ("sortOrder", "desc".to_owned()),
    ]);
    if !query.is_empty() {
        params.push(("searchFilter", query.to_owned()));
    }
    let results: Answer<Vec<Mod>> = fetch(SITE, keyed(&format!("{API}/mods/search")).await?.query(params))
        .await?
        .ok_or_else(missing)?;
    let total = results.pagination.map_or(0, |pagination| pagination.total_count);

    Ok(AddonPage {
        page,
        has_more: index + (results.data.len() as u64) < total,
        data: results.data.into_iter().map(Addon::from).collect(),
    })
}

pub async fn project(id: &str) -> laravel::Result<Addon> {
    fetch::<Answer<Mod>>(SITE, keyed(&format!("{API}/mods/{id}")).await?)
        .await?
        .map(|answer| answer.data.into())
        .ok_or_else(missing)
}

/// The address a file on CurseForge's file hosts can be downloaded from; any other address stays as it is. Its API and
/// FTB's give addresses on `edge`, which answers 404 for every file. `mediafilez` has them, but takes a `+` for a space.
pub(crate) fn working_url(url: &str) -> String {
    ["https://edge.forgecdn.net/", "https://mediafilez.forgecdn.net/"]
        .iter()
        .find_map(|host| url.strip_prefix(host))
        .map_or_else(
            || url.to_owned(),
            |path| format!("https://mediafilez.forgecdn.net/{}", path.replace('+', "%2B")),
        )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct File {
    id: u64,
    display_name: String,
    file_name: String,
    release_type: u8,
    file_date: Option<Timestamp>,
    file_length: Option<u64>,
    /// Empty when the author only allows downloads from CurseForge itself.
    download_url: Option<String>,
    #[serde(default)]
    game_versions: Vec<String>,
    #[serde(default)]
    dependencies: Vec<Dependency>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Dependency {
    mod_id: u64,
    relation_type: u8,
}

pub async fn versions(target: &Target, id: &str) -> laravel::Result<Vec<AddonVersion>> {
    let mut params = vec![("pageSize", "50".to_owned())];
    if let Some(version) = &target.game_version {
        params.push(("gameVersion", version.clone()));
    }
    if let Some(loader) = loader_type(target.loader) {
        params.push(("modLoaderType", loader.to_owned()));
    }
    let mut files = fetch::<Answer<Vec<File>>>(SITE, keyed(&format!("{API}/mods/{id}/files")).await?.query(params))
        .await?
        .ok_or_else(missing)?
        .data;
    files.sort_by_key(|file| std::cmp::Reverse(file.file_date));

    let needed: BTreeSet<u64> = files
        .iter()
        .flat_map(|file| &file.dependencies)
        .filter(|dependency| dependency.relation_type == REQUIRED)
        .map(|dependency| dependency.mod_id)
        .collect();
    let names = names(&needed).await?;

    Ok(files
        .into_iter()
        .map(|file| AddonVersion {
            id: file.id.to_string(),
            name: file.display_name,
            channel: match file.release_type {
                1 => AddonChannel::Release,
                2 => AddonChannel::Beta,
                _ => AddonChannel::Alpha,
            },
            published_at: file.file_date,
            // The list also holds loaders and "Server".
            game_versions: file
                .game_versions
                .into_iter()
                .filter(|version| version.starts_with(|c: char| c.is_ascii_digit()))
                .collect(),
            file: file.download_url.filter(|url| !url.is_empty()).map(|url| AddonFile {
                name: file.file_name,
                size: file.file_length,
                url: working_url(&url),
            }),
            dependencies: file
                .dependencies
                .into_iter()
                .filter(|dependency| dependency.relation_type == REQUIRED)
                .map(|dependency| AddonDependency {
                    project_id: Some(dependency.mod_id.to_string()),
                    name: names
                        .get(&dependency.mod_id)
                        .cloned()
                        .unwrap_or_else(|| dependency.mod_id.to_string()),
                })
                .collect(),
        })
        .collect())
}

async fn names(ids: &BTreeSet<u64>) -> laravel::Result<HashMap<u64, String>> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let request = with_key(client::post(format!("{API}/mods")))
        .await?
        .json(serde_json::json!({ "modIds": ids }));
    let mods: Option<Answer<Vec<Mod>>> = fetch(SITE, request).await?;

    Ok(mods
        .map(|answer| answer.data)
        .unwrap_or_default()
        .into_iter()
        .map(|project| (project.id, project.name))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_come_from_the_host_that_has_them() {
        for (given, working) in [
            (
                "https://edge.forgecdn.net/files/4058/404/a-1.0+mc1.19.jar",
                "https://mediafilez.forgecdn.net/files/4058/404/a-1.0%2Bmc1.19.jar",
            ),
            (
                "https://mediafilez.forgecdn.net/files/1/2/a.jar",
                "https://mediafilez.forgecdn.net/files/1/2/a.jar",
            ),
            ("https://cdn.modrinth.com/a+b.jar", "https://cdn.modrinth.com/a+b.jar"),
        ] {
            assert_eq!(working_url(given), working);
        }
    }
}
