//! Modrinth packs are `.mrpack` files: a zip with a list of downloads and a few folders of settings.
//! <https://support.modrinth.com/en/articles/8802351-modrinth-modpack-format-mrpack>

use std::collections::HashMap;

use laravel::time::Timestamp;
use serde::Deserialize;

use super::archive::Archive;
use super::{Modpack, ModpackPage, ModpackProvider, ModpackVersion, Plan, PlanArchive, PlanFile};
use super::{loader, safe_path, safe_url, sha1, unreadable};
use crate::addons::{AddonChannel, MAX_VERSIONS, fetch, missing, modrinth, request};

const API: &str = "https://api.modrinth.com/v2";
const SITE: &str = "Modrinth";
/// Where the format lets packs load files from.
const HOSTS: [&str; 4] = [
    "cdn.modrinth.com",
    "github.com",
    "raw.githubusercontent.com",
    "gitlab.com",
];

pub async fn search(query: &str, page: u64) -> laravel::Result<ModpackPage> {
    // Leaves out packs that only change how the game looks for one player.
    let facets = vec![
        vec!["project_type:modpack".to_owned()],
        vec!["server_side:required".to_owned(), "server_side:optional".to_owned()],
    ];

    Ok(ModpackPage::from_addons(
        ModpackProvider::Modrinth,
        modrinth::search_by(&facets, query, page).await?,
    ))
}

pub async fn project(id: &str) -> laravel::Result<Modpack> {
    Ok(Modpack::from_addon(
        ModpackProvider::Modrinth,
        modrinth::project(id).await?,
    ))
}

#[derive(Deserialize)]
struct Version {
    id: String,
    project_id: String,
    version_number: String,
    version_type: String,
    date_published: Option<Timestamp>,
    game_versions: Vec<String>,
    files: Vec<File>,
}

#[derive(Deserialize)]
struct File {
    url: String,
    filename: String,
    #[serde(default)]
    primary: bool,
    size: u64,
    hashes: Hashes,
}

#[derive(Deserialize)]
struct Hashes {
    sha1: Option<String>,
}

pub async fn versions(id: &str) -> laravel::Result<Vec<ModpackVersion>> {
    let versions: Vec<Version> = fetch(
        SITE,
        request(&format!("{API}/project/{id}/version")).query([("include_changelog", "false")]),
    )
    .await?
    .ok_or_else(missing)?;

    Ok(versions
        .into_iter()
        .take(MAX_VERSIONS)
        .map(|version| ModpackVersion {
            id: version.id,
            name: version.version_number,
            channel: match version.version_type.as_str() {
                "release" => AddonChannel::Release,
                "beta" => AddonChannel::Beta,
                _ => AddonChannel::Alpha,
            },
            published_at: version.date_published,
            game_versions: version.game_versions,
            memory: None,
        })
        .collect())
}

#[derive(Deserialize)]
struct Index {
    files: Vec<IndexFile>,
    dependencies: HashMap<String, String>,
}

#[derive(Deserialize)]
struct IndexFile {
    path: String,
    hashes: Hashes,
    env: Option<Environment>,
    downloads: Vec<String>,
}

#[derive(Deserialize)]
struct Environment {
    server: Option<String>,
}

pub async fn plan(project: &str, id: &str) -> laravel::Result<Plan> {
    let version: Version = fetch(SITE, request(&format!("{API}/version/{id}")))
        .await?
        .filter(|version: &Version| version.project_id == project)
        .ok_or_else(missing)?;
    let pack = version
        .files
        .iter()
        .find(|file| file.primary && file.filename.ends_with(".mrpack"))
        .or_else(|| version.files.iter().find(|file| file.filename.ends_with(".mrpack")))
        .ok_or_else(|| unreadable("it has no modpack file"))?;
    let url = safe_url(&pack.url, &HOSTS[..1]).ok_or_else(|| unreadable("its file isn't on Modrinth"))?;

    let archive = Archive::open(&url, pack.size).await?;
    let index = archive
        .read("modrinth.index.json")
        .await?
        .and_then(|bytes| serde_json::from_slice::<Index>(&bytes).ok())
        .ok_or_else(|| unreadable("it has no list of mods"))?;
    let (loader, loader_version) = index
        .dependencies
        .iter()
        .find_map(|(name, version)| Some((loader(name)?, version.clone())))
        .ok_or_else(|| unreadable("it doesn't say which mod loader it uses"))?;

    let mut files = Vec::new();
    for file in index.files {
        let server = file.env.and_then(|env| env.server);
        if server.as_deref() == Some("unsupported") {
            continue;
        }
        let path = safe_path(&file.path).ok_or_else(|| unreadable("a file in it has a path that isn't allowed"))?;
        let url = file
            .downloads
            .iter()
            .find_map(|url| safe_url(url, &HOSTS))
            .ok_or_else(|| unreadable("it loads files from a site that Modrinth doesn't allow"))?;
        files.push(PlanFile {
            path,
            url,
            sha1: file.hashes.sha1.as_deref().and_then(sha1),
        });
    }
    // The second one is only for servers, so it wins.
    let folders: Vec<String> = ["overrides", "server-overrides"]
        .into_iter()
        .filter(|folder| archive.names().any(|name| name.starts_with(&format!("{folder}/"))))
        .map(str::to_owned)
        .collect();

    Ok(Plan {
        game_version: index.dependencies.get("minecraft").cloned().unwrap_or_default(),
        loader,
        loader_version,
        java: None,
        files,
        archive: (!folders.is_empty()).then(|| PlanArchive {
            url,
            sha1: pack.hashes.sha1.as_deref().and_then(sha1),
            folders,
        }),
        missing: Vec::new(),
    })
}
