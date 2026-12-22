//! <https://docs.modrinth.com/api/>

use std::collections::{BTreeSet, HashMap};

use laravel::time::Timestamp;
use serde::Deserialize;

use super::{
    Addon, AddonChannel, AddonDependency, AddonFile, AddonFolder, AddonLoader, AddonPage, AddonProvider, AddonVersion,
    PER_PAGE, Target, fetch, missing, request,
};

const API: &str = "https://api.modrinth.com/v2";
const SITE: &str = "Modrinth";

/// The loaders whose projects also run on this one.
fn loaders(loader: AddonLoader) -> &'static [&'static str] {
    match loader {
        AddonLoader::Paper => &["paper", "spigot", "bukkit"],
        AddonLoader::Purpur => &["purpur", "paper", "spigot", "bukkit"],
        AddonLoader::Folia => &["folia"],
        AddonLoader::Spigot => &["spigot", "bukkit"],
        AddonLoader::Velocity => &["velocity"],
        AddonLoader::Waterfall => &["waterfall", "bungeecord"],
        AddonLoader::Bungeecord => &["bungeecord"],
        AddonLoader::Fabric => &["fabric"],
        AddonLoader::Quilt => &["quilt", "fabric"],
        AddonLoader::Forge => &["forge"],
        AddonLoader::Neoforge => &["neoforge"],
    }
}

pub async fn search(target: &Target, query: &str, page: u64) -> laravel::Result<AddonPage> {
    let mut facets = vec![
        loaders(target.loader)
            .iter()
            .map(|loader| format!("categories:{loader}"))
            .collect::<Vec<_>>(),
    ];
    if target.loader.folder() == AddonFolder::Mods {
        facets.push(vec!["project_type:mod".to_owned()]);
        // Leaves out mods that only do something in a player's game.
        facets.push(vec![
            "server_side:required".to_owned(),
            "server_side:optional".to_owned(),
        ]);
    } else {
        facets.push(vec!["project_type:plugin".to_owned()]);
    }
    if let Some(version) = &target.game_version {
        facets.push(vec![format!("versions:{version}")]);
    }

    search_by(&facets, query, page).await
}

/// The projects that match one of each list of facets.
pub(crate) async fn search_by(facets: &[Vec<String>], query: &str, page: u64) -> laravel::Result<AddonPage> {
    #[derive(Deserialize)]
    struct Results {
        hits: Vec<Hit>,
        total_hits: u64,
    }
    #[derive(Deserialize)]
    struct Hit {
        project_id: String,
        slug: Option<String>,
        title: String,
        description: String,
        author: Option<String>,
        icon_url: Option<String>,
        downloads: u64,
        date_modified: Option<Timestamp>,
    }

    let offset = (page - 1) * PER_PAGE;
    let results: Results = fetch(
        SITE,
        request(&format!("{API}/search")).query([
            ("query", query.to_owned()),
            ("facets", serde_json::to_string(facets)?),
            (
                "index",
                if query.is_empty() { "downloads" } else { "relevance" }.to_owned(),
            ),
            ("limit", PER_PAGE.to_string()),
            ("offset", offset.to_string()),
        ]),
    )
    .await?
    .ok_or_else(missing)?;

    Ok(AddonPage {
        page,
        has_more: offset + (results.hits.len() as u64) < results.total_hits,
        data: results
            .hits
            .into_iter()
            .map(|hit| Addon {
                provider: AddonProvider::Modrinth,
                page_url: page_url(hit.slug.as_deref().unwrap_or(&hit.project_id)),
                project_id: hit.project_id,
                name: hit.title,
                summary: hit.description,
                author: hit.author,
                icon_url: hit.icon_url.filter(|url| !url.is_empty()),
                downloads: hit.downloads,
                updated_at: hit.date_modified,
                installable: true,
            })
            .collect(),
    })
}

fn page_url(slug: &str) -> String {
    format!("https://modrinth.com/project/{slug}")
}

#[derive(Deserialize)]
struct Project {
    id: String,
    slug: Option<String>,
    title: String,
    description: String,
    icon_url: Option<String>,
    downloads: u64,
    updated: Option<Timestamp>,
}

pub async fn project(id: &str) -> laravel::Result<Addon> {
    let project: Project = fetch(SITE, request(&format!("{API}/project/{id}")))
        .await?
        .ok_or_else(missing)?;

    Ok(Addon {
        provider: AddonProvider::Modrinth,
        page_url: page_url(project.slug.as_deref().unwrap_or(&project.id)),
        project_id: project.id,
        name: project.title,
        summary: project.description,
        author: None,
        icon_url: project.icon_url.filter(|url| !url.is_empty()),
        downloads: project.downloads,
        updated_at: project.updated,
        installable: true,
    })
}

#[derive(Deserialize)]
struct Version {
    id: String,
    version_number: String,
    version_type: String,
    date_published: Option<Timestamp>,
    game_versions: Vec<String>,
    files: Vec<File>,
    #[serde(default)]
    dependencies: Vec<Dependency>,
}

#[derive(Deserialize)]
struct File {
    url: String,
    filename: String,
    #[serde(default)]
    primary: bool,
    size: Option<u64>,
}

#[derive(Deserialize)]
struct Dependency {
    project_id: Option<String>,
    file_name: Option<String>,
    dependency_type: String,
}

pub async fn versions(target: &Target, id: &str) -> laravel::Result<Vec<AddonVersion>> {
    let mut query = vec![("loaders", serde_json::to_string(loaders(target.loader))?)];
    if let Some(version) = &target.game_version {
        query.push(("game_versions", serde_json::to_string(&[version])?));
    }
    let mut versions: Vec<Version> = fetch(SITE, request(&format!("{API}/project/{id}/version")).query(query))
        .await?
        .ok_or_else(missing)?;
    versions.truncate(super::MAX_VERSIONS);

    let needed: BTreeSet<&str> = versions
        .iter()
        .flat_map(|version| &version.dependencies)
        .filter(|dependency| dependency.dependency_type == "required")
        .filter_map(|dependency| dependency.project_id.as_deref())
        .collect();
    let names = names(&needed).await?;

    Ok(versions
        .into_iter()
        .map(|version| {
            let dependencies = version
                .dependencies
                .into_iter()
                .filter(|dependency| dependency.dependency_type == "required")
                .filter_map(|dependency| {
                    let name = dependency
                        .project_id
                        .as_ref()
                        .and_then(|id| names.get(id).cloned())
                        .or(dependency.file_name)
                        .or_else(|| dependency.project_id.clone())?;
                    Some(AddonDependency {
                        project_id: dependency.project_id,
                        name,
                    })
                })
                .collect();
            let mut files = version.files;
            let index = files.iter().position(|file| file.primary).unwrap_or(0);
            let file = (index < files.len()).then(|| files.swap_remove(index));

            AddonVersion {
                id: version.id,
                name: version.version_number,
                channel: match version.version_type.as_str() {
                    "release" => AddonChannel::Release,
                    "beta" => AddonChannel::Beta,
                    _ => AddonChannel::Alpha,
                },
                published_at: version.date_published,
                game_versions: version.game_versions,
                file: file.map(|file| AddonFile {
                    name: file.filename,
                    size: file.size,
                    url: file.url,
                }),
                dependencies,
            }
        })
        .collect())
}

async fn names(ids: &BTreeSet<&str>) -> laravel::Result<HashMap<String, String>> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let projects: Option<Vec<Project>> = fetch(
        SITE,
        request(&format!("{API}/projects")).query([("ids", serde_json::to_string(ids)?)]),
    )
    .await?;

    Ok(projects
        .unwrap_or_default()
        .into_iter()
        .map(|project| (project.id, project.title))
        .collect())
}

pub async fn game_versions() -> laravel::Result<Vec<String>> {
    #[derive(Deserialize)]
    struct GameVersion {
        version: String,
        version_type: String,
    }

    let versions: Vec<GameVersion> = fetch(SITE, request(&format!("{API}/tag/game_version")))
        .await?
        .ok_or_else(missing)?;

    Ok(versions
        .into_iter()
        .filter(|version| version.version_type == "release")
        .map(|version| version.version)
        .collect())
}
