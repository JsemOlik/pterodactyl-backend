//! Feed the Beast's own packs. Its API lists every file of every version, which is also what FTB's installer uses.

use laravel::cache;
use laravel::prelude::*;
use laravel::stream::{self, StreamExt};
use laravel::time::Timestamp;
use serde::Deserialize;

use super::{Modpack, ModpackPage, ModpackProvider, ModpackVersion, Plan, PlanFile};
use super::{loader, safe_path, safe_url, sha1, unreadable};
use crate::addons::{AddonChannel, MAX_VERSIONS, PER_PAGE, fetch, missing, request};

const API: &str = "https://api.feed-the-beast.com/v1/modpacks/public/modpack";
const SITE: &str = "Feed the Beast";
const HOSTS: [&str; 7] = [
    "files.feed-the-beast.com",
    "cdn.feed-the-beast.com",
    "dist.modpacks.ch",
    "edge.forgecdn.net",
    "mediafilez.forgecdn.net",
    "media.forgecdn.net",
    "cdn.modrinth.com",
];

#[derive(Deserialize)]
struct Results {
    #[serde(default)]
    packs: Vec<u64>,
}

#[derive(Deserialize)]
struct Pack {
    id: u64,
    name: String,
    #[serde(default)]
    slug: String,
    #[serde(default)]
    synopsis: String,
    #[serde(default)]
    installs: u64,
    updated: Option<i64>,
    #[serde(default)]
    art: Vec<Art>,
    #[serde(default)]
    versions: Vec<Version>,
}

#[derive(Deserialize)]
struct Art {
    url: String,
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Deserialize)]
struct Version {
    id: u64,
    name: String,
    #[serde(rename = "type", default)]
    kind: String,
    updated: Option<i64>,
    #[serde(default)]
    private: bool,
    #[serde(default)]
    targets: Vec<Target>,
    specs: Option<Specs>,
}

#[derive(Deserialize)]
struct Target {
    name: String,
    version: String,
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Deserialize)]
struct Specs {
    recommended: Option<u64>,
}

#[derive(Deserialize)]
struct Details {
    targets: Vec<Target>,
    files: Vec<File>,
}

#[derive(Deserialize)]
struct File {
    path: String,
    name: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    mirrors: Vec<String>,
    #[serde(default)]
    sha1: String,
    #[serde(default)]
    clientonly: bool,
}

impl From<Pack> for Modpack {
    fn from(pack: Pack) -> Self {
        Self {
            provider: ModpackProvider::Ftb,
            page_url: if pack.slug.is_empty() {
                "https://www.feed-the-beast.com/modpacks".to_owned()
            } else {
                format!("https://www.feed-the-beast.com/modpacks/{}-{}", pack.id, pack.slug)
            },
            project_id: pack.id.to_string(),
            name: pack.name,
            summary: pack.synopsis,
            author: Some("FTB".to_owned()),
            icon_url: pack.art.into_iter().find(|art| art.kind == "square").map(|art| art.url),
            downloads: pack.installs,
            updated_at: time(pack.updated),
        }
    }
}

fn time(second: Option<i64>) -> Option<Timestamp> {
    Timestamp::from_second(second.filter(|second| *second > 0)?).ok()
}

async fn pack(id: &str) -> laravel::Result<Pack> {
    fetch(SITE, request(&format!("{API}/{id}"))).await?.ok_or_else(missing)
}

pub async fn search(query: &str, page: u64) -> laravel::Result<ModpackPage> {
    let request = if query.is_empty() {
        request(&format!("{API}/popular/installs/500"))
    } else {
        request(&format!("{API}/search/100")).query([("term", query)])
    };
    let found: Results = fetch(SITE, request).await?.ok_or_else(missing)?;

    // The results are only ids, so each pack on the page is looked up. There are about a hundred in all.
    let skip = usize::try_from((page - 1) * PER_PAGE)?;
    let shown = usize::try_from(PER_PAGE)?;
    let ids: Vec<u64> = found.packs.iter().copied().skip(skip).take(shown).collect();
    let data = stream::iter(ids)
        .map(|id| async move {
            // Kept longer than a page of results, so searching around doesn't ask for the same packs.
            cache::remember(&format!("addons:ftb:{id}"), 1.hour(), async || {
                Ok(pack(&id.to_string())
                    .await
                    .ok()
                    .filter(|pack| !pack.versions.is_empty())
                    .map(Modpack::from))
            })
            .await
        })
        .buffered(8)
        .filter_map(|pack| async { pack.ok().flatten() })
        .collect()
        .await;

    Ok(ModpackPage {
        data,
        page,
        has_more: found.packs.len() > skip + shown,
    })
}

pub async fn project(id: &str) -> laravel::Result<Modpack> {
    Ok(pack(id).await?.into())
}

pub async fn versions(id: &str) -> laravel::Result<Vec<ModpackVersion>> {
    let mut versions = pack(id).await?.versions;
    versions.retain(|version| !version.private);
    versions.sort_by_key(|version| std::cmp::Reverse((version.updated, version.id)));

    Ok(versions
        .into_iter()
        .take(MAX_VERSIONS)
        .map(|version| ModpackVersion {
            id: version.id.to_string(),
            name: version.name,
            channel: match version.kind.to_ascii_lowercase().as_str() {
                "release" => AddonChannel::Release,
                "alpha" => AddonChannel::Alpha,
                _ => AddonChannel::Beta,
            },
            published_at: time(version.updated),
            game_versions: version
                .targets
                .into_iter()
                .filter(|target| target.kind == "game")
                .map(|target| target.version)
                .collect(),
            memory: version.specs.and_then(|specs| specs.recommended).filter(|mib| *mib > 0),
        })
        .collect())
}

pub async fn plan(project: &str, version: &str) -> laravel::Result<Plan> {
    let details: Details = fetch(SITE, request(&format!("{API}/{project}/{version}")))
        .await?
        .ok_or_else(missing)?;
    let target = |kind: &str| details.targets.iter().find(|target| target.kind == kind);
    let (loader, loader_version) = target("modloader")
        .and_then(|target| Some((loader(&target.name)?, target.version.clone())))
        .ok_or_else(|| unreadable("it doesn't say which mod loader it uses"))?;

    let mut files = Vec::new();
    for file in &details.files {
        if file.clientonly {
            continue;
        }
        let path = safe_path(&format!("{}/{}", file.path, file.name))
            .ok_or_else(|| unreadable("a file in it has a path that isn't allowed"))?;
        let url = std::iter::once(&file.url)
            .chain(&file.mirrors)
            .find_map(|url| safe_url(url, &HOSTS))
            .ok_or_else(|| {
                tracing::warn!(
                    project,
                    version,
                    path,
                    url = file.url,
                    "an FTB file is on a host that isn't known"
                );
                unreadable("one of its files can't be downloaded")
            })?;
        files.push(PlanFile {
            path,
            url,
            sha1: sha1(&file.sha1),
        });
    }

    Ok(Plan {
        game_version: target("game").map(|target| target.version.clone()).unwrap_or_default(),
        loader,
        loader_version,
        // Like `8.0.312+7`.
        java: target("runtime").and_then(|target| target.version.split('.').next()?.parse().ok()),
        files,
        archive: None,
        missing: Vec::new(),
    })
}
