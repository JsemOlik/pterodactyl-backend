//! CurseForge packs are a zip with a list of mods, made for players. Many authors add a second zip for servers, which
//! leaves out what only works in a player's game, so that one is used when it has the mods in it.

use std::collections::{BTreeSet, HashMap};

use laravel::http::client;
use laravel::time::Timestamp;
use serde::Deserialize;
use serde_json::json;

use super::archive::Archive;
use super::{MissingMod, Modpack, ModpackPage, ModpackProvider, ModpackVersion, Plan, PlanArchive, PlanFile};
use super::{loader, safe_path, safe_url, sha1, unreadable};
use crate::addons::curseforge::{self, API, Answer, SITE, keyed, with_key};
use crate::addons::{AddonChannel, AddonLoader, fetch, is_jar_name, missing};

const MODPACKS: &str = "4471";
const MODS: u64 = 6;
const HOSTS: [&str; 2] = ["edge.forgecdn.net", "mediafilez.forgecdn.net"];
/// `algo` of a SHA-1 hash.
const SHA1: u8 = 1;

pub async fn search(query: &str, page: u64) -> laravel::Result<ModpackPage> {
    Ok(ModpackPage::from_addons(
        ModpackProvider::Curseforge,
        curseforge::search_class(MODPACKS, Vec::new(), query, page).await?,
    ))
}

pub async fn project(id: &str) -> laravel::Result<Modpack> {
    Ok(Modpack::from_addon(
        ModpackProvider::Curseforge,
        curseforge::project(id).await?,
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct File {
    id: u64,
    mod_id: u64,
    display_name: String,
    file_name: String,
    release_type: u8,
    file_date: Option<Timestamp>,
    #[serde(default)]
    file_length: u64,
    /// Empty when the author only allows downloads from CurseForge itself.
    download_url: Option<String>,
    #[serde(default)]
    hashes: Vec<Hash>,
    /// Also holds loaders, and `Client` and `Server`.
    #[serde(default)]
    game_versions: Vec<String>,
    server_pack_file_id: Option<u64>,
    is_server_pack: Option<bool>,
}

#[derive(Deserialize)]
struct Hash {
    value: String,
    algo: u8,
}

impl File {
    fn url(&self) -> Option<String> {
        safe_url(self.download_url.as_deref()?, &HOSTS)
    }

    fn sha1(&self) -> Option<String> {
        self.hashes
            .iter()
            .find(|hash| hash.algo == SHA1)
            .and_then(|hash| sha1(&hash.value))
    }

    fn only_for_players(&self) -> bool {
        let has = |name: &str| self.game_versions.iter().any(|version| version == name);
        has("Client") && !has("Server")
    }
}

pub async fn versions(id: &str) -> laravel::Result<Vec<ModpackVersion>> {
    let mut files = fetch::<Answer<Vec<File>>>(
        SITE,
        keyed(&format!("{API}/mods/{id}/files"))
            .await?
            .query([("pageSize", "50")]),
    )
    .await?
    .ok_or_else(missing)?
    .data;
    files.retain(|file| !file.is_server_pack.unwrap_or(false) && file.url().is_some());
    files.sort_by_key(|file| std::cmp::Reverse(file.file_date));

    Ok(files
        .into_iter()
        .map(|file| ModpackVersion {
            id: file.id.to_string(),
            name: file.display_name,
            channel: match file.release_type {
                1 => AddonChannel::Release,
                2 => AddonChannel::Beta,
                _ => AddonChannel::Alpha,
            },
            published_at: file.file_date,
            game_versions: file
                .game_versions
                .into_iter()
                .filter(|version| version.starts_with(|c: char| c.is_ascii_digit()))
                .collect(),
            memory: None,
        })
        .collect())
}

#[derive(Deserialize)]
struct Manifest {
    minecraft: Minecraft,
    #[serde(default)]
    files: Vec<ManifestFile>,
    #[serde(default = "overrides")]
    overrides: String,
}

fn overrides() -> String {
    "overrides".to_owned()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Minecraft {
    version: String,
    #[serde(default)]
    mod_loaders: Vec<ModLoader>,
}

#[derive(Deserialize)]
struct ModLoader {
    id: String,
    #[serde(default)]
    primary: bool,
}

#[derive(Deserialize)]
struct ManifestFile {
    #[serde(rename = "fileID")]
    file_id: u64,
    #[serde(default = "required")]
    required: bool,
}

fn required() -> bool {
    true
}

async fn file(project: &str, id: &str) -> laravel::Result<File> {
    Ok(
        fetch::<Answer<File>>(SITE, keyed(&format!("{API}/mods/{project}/files/{id}")).await?)
            .await?
            .ok_or_else(missing)?
            .data,
    )
}

pub async fn plan(project: &str, version: &str) -> laravel::Result<Plan> {
    let pack = file(project, version).await?;
    let url = pack
        .url()
        .ok_or_else(|| unreadable("its author only allows downloads from CurseForge itself"))?;
    let archive = Archive::open(&url, pack.file_length).await?;
    let manifest = archive
        .read("manifest.json")
        .await?
        .and_then(|bytes| serde_json::from_slice::<Manifest>(&bytes).ok())
        .ok_or_else(|| unreadable("it has no list of mods"))?;
    let (loader, loader_version) =
        loader_of(&manifest.minecraft).ok_or_else(|| unreadable("it doesn't say which mod loader it uses"))?;
    let mut plan = Plan {
        game_version: manifest.minecraft.version,
        loader,
        loader_version,
        java: None,
        files: Vec::new(),
        archive: None,
        missing: Vec::new(),
    };

    if let Some(id) = pack.server_pack_file_id
        && let Some(archive) = server_pack(project, id).await
    {
        plan.archive = Some(archive);
        return Ok(plan);
    }

    let wanted: BTreeSet<u64> = manifest
        .files
        .iter()
        .filter(|file| file.required)
        .map(|file| file.file_id)
        .collect();
    (plan.files, plan.missing) = mods(&wanted).await?;
    let folder = manifest.overrides.trim_matches('/').to_owned();
    if safe_path(&folder).is_some() && archive.names().any(|name| name.starts_with(&format!("{folder}/"))) {
        plan.archive = Some(PlanArchive {
            url,
            sha1: pack.sha1(),
            folders: vec![folder],
        });
    }

    Ok(plan)
}

/// `forge-47.2.0`, or on some packs `neoforge-1.20.1-47.1.106`.
fn loader_of(minecraft: &Minecraft) -> Option<(AddonLoader, String)> {
    let id = &minecraft
        .mod_loaders
        .iter()
        .find(|loader| loader.primary)
        .or(minecraft.mod_loaders.first())?
        .id;
    let (name, version) = id.split_once('-')?;
    let version = version
        .strip_prefix(&format!("{}-", minecraft.version))
        .unwrap_or(version);

    Some((loader(name)?, version.to_owned()))
}

/// The server zip, if it can be used as it is. Some only hold a script that downloads the rest, and those are left
/// alone. Anything wrong with it only means the players' list of mods gets used.
async fn server_pack(project: &str, id: u64) -> Option<PlanArchive> {
    let file = file(project, &id.to_string()).await.ok()?;
    let url = file.url()?;
    let archive = Archive::open(&url, file.file_length).await.ok()?;
    let folder = mods_parent(archive.names())?;

    Some(PlanArchive {
        url,
        sha1: file.sha1(),
        folders: vec![folder],
    })
}

/// The folder that the `mods` folder with jars is in: usually the root, or one named after the pack.
fn mods_parent<'a>(names: impl Iterator<Item = &'a str>) -> Option<String> {
    names
        .filter_map(|name| {
            let (folder, jar) = name.rsplit_once('/')?;
            let parent = if folder == "mods" {
                ""
            } else {
                folder.strip_suffix("/mods")?
            };
            is_jar_name(jar).then_some(parent)
        })
        .min_by_key(|parent| parent.len())
        .filter(|parent| parent.is_empty() || safe_path(parent).is_some())
        .map(str::to_owned)
}

/// The mods behind the file ids, without the ones that are only for players, and the ones that can't be downloaded.
async fn mods(ids: &BTreeSet<u64>) -> laravel::Result<(Vec<PlanFile>, Vec<MissingMod>)> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Mod {
        id: u64,
        name: String,
        class_id: Option<u64>,
        links: Option<Links>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Links {
        website_url: Option<String>,
    }

    if ids.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let request = with_key(client::post(format!("{API}/mods/files")))
        .await?
        .json(json!({ "fileIds": ids }));
    let files = fetch::<Answer<Vec<File>>>(SITE, request)
        .await?
        .ok_or_else(missing)?
        .data;
    let projects: BTreeSet<u64> = files.iter().map(|file| file.mod_id).collect();
    let request = with_key(client::post(format!("{API}/mods")))
        .await?
        .json(json!({ "modIds": projects }));
    let projects: HashMap<u64, Mod> = fetch::<Answer<Vec<Mod>>>(SITE, request)
        .await?
        .ok_or_else(missing)?
        .data
        .into_iter()
        .map(|project| (project.id, project))
        .collect();

    let (mut found, mut unavailable) = (Vec::new(), Vec::new());
    for file in files {
        let project = projects.get(&file.mod_id);
        // Resource packs and shaders are only for players too.
        let is_mod = project.is_none_or(|project| project.class_id.is_none_or(|class| class == MODS));
        if !is_mod || file.only_for_players() {
            continue;
        }
        let path = safe_path(&format!("mods/{}", file.file_name)).filter(|_| !file.file_name.contains('/'));
        match (file.url(), path) {
            (Some(url), Some(path)) => found.push(PlanFile {
                path,
                url,
                sha1: file.sha1(),
            }),
            _ => unavailable.push(MissingMod {
                name: project.map_or(file.display_name, |project| project.name.clone()),
                page_url: project
                    .and_then(|project| project.links.as_ref()?.website_url.clone())
                    .filter(|url| url.starts_with("https://"))
                    .unwrap_or_else(|| format!("https://www.curseforge.com/projects/{}", file.mod_id)),
            }),
        }
    }

    Ok((found, unavailable))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mods_folder_shows_where_a_server_pack_starts() {
        let parent = |names: &[&str]| mods_parent(names.iter().copied());
        assert_eq!(parent(&["mods/a.jar", "config/x/mods/b.jar"]).as_deref(), Some(""));
        assert_eq!(
            parent(&["Pack-1.0/", "Pack-1.0/mods/a.jar"]).as_deref(),
            Some("Pack-1.0")
        );
        // Only a script, or settings that happen to be in a folder called mods.
        assert_eq!(parent(&["start.sh", "mods/readme.txt"]), None);
        assert_eq!(parent(&["../mods/a.jar"]), None);
    }

    #[test]
    fn loaders_are_read_from_their_id() {
        let read = |id: &str| {
            loader_of(&Minecraft {
                version: "1.20.1".to_owned(),
                mod_loaders: vec![ModLoader {
                    id: id.to_owned(),
                    primary: true,
                }],
            })
        };
        assert_eq!(read("forge-47.2.0"), Some((AddonLoader::Forge, "47.2.0".to_owned())));
        assert_eq!(
            read("neoforge-1.20.1-47.1.106"),
            Some((AddonLoader::Neoforge, "47.1.106".to_owned()))
        );
        assert_eq!(read("rift-1"), None);
    }
}
