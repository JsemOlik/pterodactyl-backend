//! <https://hangar.papermc.io/api-docs>

use std::collections::HashMap;

use laravel::time::Timestamp;
use serde::Deserialize;

use super::{
    Addon, AddonChannel, AddonDependency, AddonFile, AddonLoader, AddonPage, AddonProvider, AddonVersion, PER_PAGE,
    Target, fetch, missing, request,
};

const API: &str = "https://hangar.papermc.io/api/v1";
const SITE: &str = "Hangar";

fn platform(loader: AddonLoader) -> &'static str {
    match loader {
        AddonLoader::Velocity => "VELOCITY",
        AddonLoader::Waterfall => "WATERFALL",
        _ => "PAPER",
    }
}

#[derive(Deserialize)]
struct Page<T> {
    pagination: Pagination,
    result: Vec<T>,
}

#[derive(Deserialize)]
struct Pagination {
    count: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Project {
    id: u64,
    name: String,
    namespace: Namespace,
    #[serde(default)]
    description: String,
    stats: Stats,
    last_updated: Option<Timestamp>,
    avatar_url: Option<String>,
}

#[derive(Deserialize)]
struct Namespace {
    owner: String,
    slug: String,
}

#[derive(Deserialize)]
struct Stats {
    downloads: u64,
}

impl From<Project> for Addon {
    fn from(project: Project) -> Self {
        Self {
            provider: AddonProvider::Hangar,
            project_id: project.id.to_string(),
            page_url: format!(
                "https://hangar.papermc.io/{}/{}",
                project.namespace.owner, project.namespace.slug
            ),
            name: project.name,
            summary: project.description,
            author: Some(project.namespace.owner),
            icon_url: project.avatar_url,
            downloads: project.stats.downloads,
            updated_at: project.last_updated,
            installable: true,
        }
    }
}

pub async fn search(target: &Target, query: &str, page: u64) -> laravel::Result<AddonPage> {
    let offset = (page - 1) * PER_PAGE;
    let mut params = vec![
        ("platform", platform(target.loader).to_owned()),
        ("limit", PER_PAGE.to_string()),
        ("offset", offset.to_string()),
        // Its own order for a search puts plugins nobody uses first.
        ("sort", "-downloads".to_owned()),
    ];
    if !query.is_empty() {
        params.push(("query", query.to_owned()));
    }
    if target.loader == AddonLoader::Folia {
        params.push(("tag", "SUPPORTS_FOLIA".to_owned()));
    }
    if let Some(version) = &target.game_version {
        params.push(("version", version.clone()));
    }
    let results: Page<Project> = fetch(SITE, request(&format!("{API}/projects")).query(params))
        .await?
        .ok_or_else(missing)?;

    Ok(AddonPage {
        page,
        has_more: offset + (results.result.len() as u64) < results.pagination.count,
        data: results.result.into_iter().map(Addon::from).collect(),
    })
}

pub async fn project(id: &str) -> laravel::Result<Addon> {
    fetch::<Project>(SITE, request(&format!("{API}/projects/{id}")))
        .await?
        .map(Addon::from)
        .ok_or_else(missing)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Version {
    id: u64,
    name: String,
    created_at: Option<Timestamp>,
    channel: Channel,
    downloads: HashMap<String, Download>,
    #[serde(default)]
    plugin_dependencies: HashMap<String, Vec<Dependency>>,
    #[serde(default)]
    platform_dependencies: HashMap<String, Vec<String>>,
}

#[derive(Deserialize)]
struct Channel {
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Download {
    file_info: Option<FileInfo>,
    download_url: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileInfo {
    name: String,
    size_bytes: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Dependency {
    name: String,
    project_id: Option<u64>,
    required: bool,
}

pub async fn versions(target: &Target, id: &str) -> laravel::Result<Vec<AddonVersion>> {
    // Some projects publish every commit as a snapshot, which would bury the releases.
    let releases = page_of_versions(target, id, Some("Release")).await?;
    let versions = if releases.is_empty() {
        page_of_versions(target, id, None).await?
    } else {
        releases
    };
    let platform = platform(target.loader);

    Ok(versions
        .into_iter()
        .map(|mut version| AddonVersion {
            id: version.id.to_string(),
            name: version.name,
            channel: match version.channel.name.to_ascii_lowercase().as_str() {
                "release" => AddonChannel::Release,
                "alpha" => AddonChannel::Alpha,
                _ => AddonChannel::Beta,
            },
            published_at: version.created_at,
            game_versions: version.platform_dependencies.remove(platform).unwrap_or_default(),
            file: version.downloads.remove(platform).and_then(|download| {
                let info = download.file_info?;
                Some(AddonFile {
                    name: info.name,
                    size: info.size_bytes,
                    url: download.download_url?,
                })
            }),
            dependencies: version
                .plugin_dependencies
                .remove(platform)
                .unwrap_or_default()
                .into_iter()
                .filter(|dependency| dependency.required)
                .map(|dependency| AddonDependency {
                    project_id: dependency.project_id.map(|id| id.to_string()),
                    name: dependency.name,
                })
                .collect(),
        })
        .collect())
}

async fn page_of_versions(target: &Target, id: &str, channel: Option<&str>) -> laravel::Result<Vec<Version>> {
    let mut params = vec![
        ("platform", platform(target.loader).to_owned()),
        ("limit", "25".to_owned()),
    ];
    if let Some(version) = &target.game_version {
        params.push(("platformVersion", version.clone()));
    }
    if let Some(channel) = channel {
        params.push(("channel", channel.to_owned()));
    }

    Ok(
        fetch::<Page<Version>>(SITE, request(&format!("{API}/projects/{id}/versions")).query(params))
            .await?
            .ok_or_else(missing)?
            .result,
    )
}
