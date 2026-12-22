//! The worlds of a Minecraft server: folders with a `level.dat` in them. `level-name` in `server.properties` says which
//! one the server runs. Spigot and Paper keep the Nether and the End in folders of their own, named after the world.

mod archive;
pub mod properties;

use std::collections::BTreeSet;
use std::time::Duration;

use laravel::cache;
use laravel::http::client;
use laravel::prelude::*;
use laravel::stream::{self, StreamExt};
use serde::{Deserialize, Serialize};
use tokio::time::{Instant, timeout_at};
use utoipa::ToSchema;

use crate::models::{Node, Server};
use crate::wings::files::{self, FileObject};
use crate::wings::server_details;

pub use archive::{export, import};

pub const PROPERTIES: &str = "server.properties";
const MAX_PROPERTIES: u64 = 1024 * 1024;
const MARKER: &str = "level.dat";
const DIMENSIONS: [&str; 2] = ["_nether", "_the_end"];
/// What a reset can keep: data packs, and the settings Forge, NeoForge and Paper keep in the world.
const SETTINGS: [&str; 3] = ["datapacks", "serverconfig", "paper-world.yml"];

/// Folders that never hold a world, and names a world can't have.
const RESERVED: [&str; 12] = [
    "bundler",
    "cache",
    "config",
    "crash-reports",
    "defaultconfigs",
    "kubejs",
    "libraries",
    "logs",
    "mods",
    "plugins",
    "scripts",
    "versions",
];
const ARCHIVES: [&str; 3] = [".zip", ".tar.gz", ".tgz"];

const AT_ONCE: usize = 8;
const MAX_CANDIDATES: usize = 100;
/// Measuring a world takes a listing for each folder in it.
const MAX_FOLDERS: usize = 300;
const MAX_TIME: Duration = Duration::from_secs(8);

#[derive(Debug, Serialize, ToSchema)]
pub struct World {
    pub name: String,
    /// Whether it's the one the server runs.
    pub active: bool,
    /// Its folders: its own, and the Nether's and the End's when they're separate.
    pub folders: Vec<String>,
    /// In bytes. Empty when it has too many folders to measure.
    pub size: Option<u64>,
    /// When the game last saved it (RFC 3339).
    pub saved_at: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct WorldArchive {
    pub file: String,
    /// In bytes.
    pub size: u64,
    /// When it was made (RFC 3339).
    pub modified: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct Worlds {
    /// The world in the server's settings. When there's no such world, the server makes it the next time it starts.
    pub active: String,
    pub worlds: Vec<World>,
    /// Archives in the server's root, which may have a world in them.
    pub archives: Vec<WorldArchive>,
    /// Whether the server is stopped, which changing its worlds needs.
    pub stopped: bool,
    /// The import or download being prepared, or the last one if it was a moment ago.
    pub task: Option<WorldTask>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum WorldTaskKind {
    Import,
    Export,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum WorldTaskState {
    Running,
    Done,
    Failed,
}

/// Something that takes too long to wait for: unpacking a world, or packing one.
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct WorldTask {
    pub id: String,
    pub kind: WorldTaskKind,
    pub state: WorldTaskState,
    pub world: String,
    /// The archive that was made, once an export is done.
    pub file: Option<String>,
    /// Why it failed.
    pub error: Option<String>,
}

/// A server's root folder and settings.
pub struct Root {
    pub entries: Vec<FileObject>,
    pub properties: Vec<u8>,
}

impl Root {
    pub async fn load(node: &Node, server: &Server) -> Result<Self, client::Error> {
        let entries = files::list(node, server, "/").await?;
        // Wings fails on files that aren't there.
        let properties = if entries.iter().any(|file| file.file && file.name == PROPERTIES) {
            files::contents(node, server, PROPERTIES, MAX_PROPERTIES)
                .await?
                .unwrap_or_default()
        } else {
            Vec::new()
        };

        Ok(Self { entries, properties })
    }

    /// The world the server runs, or will make.
    pub fn active(&self) -> String {
        let name = properties::get(&self.properties, "level-name").unwrap_or_default();
        let name = name.trim().trim_start_matches("./").trim_matches('/');
        if name.is_empty() {
            "world".to_owned()
        } else {
            name.to_owned()
        }
    }

    fn has_folder(&self, name: &str) -> bool {
        self.entries.iter().any(|file| file.directory && file.name == name)
    }

    /// The folders a world in the root would take up, of which there may be none.
    fn folders(&self, world: &str) -> Vec<String> {
        std::iter::once(world.to_owned())
            .chain(DIMENSIONS.map(|dimension| format!("{world}{dimension}")))
            .filter(|folder| self.has_folder(folder))
            .collect()
    }

    /// Refuses a name that can't be a new world's.
    pub fn check_new(&self, name: &str) -> laravel::Result<()> {
        if !is_world_name(name) {
            return Err(laravel::abort_with(
                422,
                "Use letters, numbers, spaces, dots, dashes and underscores for the name, and don't end it in _nether \
                 or _the_end.",
            ));
        }
        let taken = std::iter::once(name.to_owned())
            .chain(DIMENSIONS.map(|dimension| format!("{name}{dimension}")))
            .any(|folder| self.entries.iter().any(|file| file.name.eq_ignore_ascii_case(&folder)));
        if taken || RESERVED.iter().any(|reserved| name.eq_ignore_ascii_case(reserved)) {
            return Err(laravel::abort_with(
                422,
                format!("The server already has something called “{name}”. Pick another name."),
            ));
        }

        Ok(())
    }
}

fn is_world_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b" ._-".contains(&byte))
        && !name.starts_with(['.', ' '])
        && !name.ends_with(['.', ' '])
        && !DIMENSIONS.iter().any(|dimension| name.ends_with(dimension))
}

pub fn is_archive(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    ARCHIVES.iter().any(|extension| name.ends_with(extension))
}

/// Everything about the server's worlds.
pub async fn all(node: &Node, server: &Server) -> laravel::Result<Worlds> {
    let failed = |error| files::error(node, server, error);
    let (root, details) = tokio::join!(Root::load(node, server), server_details(node, server));
    let (root, details) = (root.map_err(failed)?, details.map_err(failed)?);
    let active = root.active();

    let worlds = stream::iter(find(node, server, &root).await.map_err(failed)?)
        .map(async |(name, saved_at)| {
            let folders = if name.contains('/') {
                vec![name.clone()]
            } else {
                root.folders(&name)
            };
            World {
                active: name == active,
                size: size(node, server, &folders, &saved_at).await,
                folders,
                name,
                saved_at,
            }
        })
        .buffered(3)
        .collect()
        .await;
    let mut archives: Vec<WorldArchive> = root
        .entries
        .iter()
        .filter(|file| file.file && is_archive(&file.name))
        .map(|file| WorldArchive {
            file: file.name.clone(),
            size: u64::try_from(file.size).unwrap_or_default(),
            modified: file.modified.clone(),
        })
        .collect();
    archives.sort_by(|a, b| b.modified.cmp(&a.modified));

    Ok(Worlds {
        active,
        worlds,
        archives,
        stopped: details.state == "offline",
        task: cache::get(&task_key(server)).await?,
    })
}

/// The worlds' names, the active one first, with when each was saved.
async fn find(node: &Node, server: &Server, root: &Root) -> Result<Vec<(String, String)>, client::Error> {
    let active = root.active();
    let mut candidates: Vec<String> = root
        .entries
        .iter()
        .filter(|file| file.directory && !file.symlink && !file.name.starts_with('.'))
        .map(|file| file.name.clone())
        .filter(|name| !RESERVED.contains(&name.as_str()))
        // The Nether and the End belong to their world.
        .filter(|name| {
            !DIMENSIONS
                .iter()
                .any(|dimension| name.strip_suffix(dimension).is_some_and(|world| root.has_folder(world)))
        })
        .collect();
    candidates.sort_by_key(|name| (*name != active, name.to_lowercase()));
    candidates.truncate(MAX_CANDIDATES);

    let listed: Vec<_> = stream::iter(candidates)
        .map(async |name| {
            let entries = files::list(node, server, &format!("/{name}")).await;
            (name, entries)
        })
        .buffered(AT_ONCE)
        .collect()
        .await;
    let mut worlds = Vec::new();
    // Some setups keep them all in a folder of their own. Wings fails when it isn't there yet.
    if active.contains('/')
        && let Ok(entries) = files::list(node, server, &format!("/{active}")).await
        && let Some(saved_at) = saved(&entries)
    {
        worlds.push((active, saved_at));
    }
    for (name, entries) in listed {
        if let Some(saved_at) = saved(&entries?) {
            worlds.push((name, saved_at));
        }
    }

    Ok(worlds)
}

fn saved(entries: &[FileObject]) -> Option<String> {
    entries
        .iter()
        .find(|file| file.file && file.name == MARKER)
        .map(|file| file.modified.clone())
}

/// How many bytes the folders take. Remembered until the world is saved again, or an hour.
async fn size(node: &Node, server: &Server, folders: &[String], saved_at: &str) -> Option<u64> {
    let key = format!("worlds:size:{}:{}:{saved_at}", server.id, folders.join(":"));
    if let Ok(Some(size)) = cache::get::<Option<u64>>(&key).await {
        return size;
    }
    let size = measure(node, server, folders).await;
    if let Err(error) = cache::put(&key, size, 1.hour()).await {
        tracing::warn!(?error, "couldn't remember a world's size");
    }

    size
}

async fn measure(node: &Node, server: &Server, folders: &[String]) -> Option<u64> {
    let deadline = Instant::now() + MAX_TIME;
    let mut waiting: Vec<String> = folders.iter().map(|folder| format!("/{folder}")).collect();
    let (mut size, mut seen) = (0, 0);
    while !waiting.is_empty() {
        seen += waiting.len();
        if seen > MAX_FOLDERS {
            return None;
        }
        let mut listings = stream::iter(std::mem::take(&mut waiting))
            .map(async |folder| {
                let entries = files::list(node, server, &folder).await;
                (folder, entries)
            })
            .buffer_unordered(AT_ONCE);
        while let Some((folder, entries)) = timeout_at(deadline, listings.next()).await.ok()? {
            for file in entries.ok()? {
                if file.directory {
                    // A link could lead around in circles.
                    if !file.symlink {
                        waiting.push(format!("{folder}/{}", file.name));
                    }
                } else {
                    size += u64::try_from(file.size).unwrap_or_default();
                }
            }
        }
    }

    Some(size)
}

/// Refuses while the server runs: it holds its world open, and writes it, and its settings, back when it stops.
pub async fn check_stopped(node: &Node, server: &Server) -> laravel::Result<()> {
    let details = server_details(node, server)
        .await
        .map_err(|error| files::error(node, server, error))?;
    if details.state == "offline" {
        Ok(())
    } else {
        Err(laravel::abort_with(
            409,
            "Stop the server first. It saves its world until it's fully stopped.",
        ))
    }
}

/// Makes `name` the world the server runs from its next start. `seed` is for a world that isn't there yet: an empty one
/// makes it random. Without `seed` the setting stays.
pub async fn activate(
    node: &Node,
    server: &Server,
    root: &Root,
    name: &str,
    seed: Option<&str>,
) -> Result<(), client::Error> {
    let mut file = properties::set(&root.properties, "level-name", name);
    if let Some(seed) = seed {
        file = properties::set(&file, "level-seed", seed);
    }

    files::write(node, server, PROPERTIES, file).await
}

/// Deletes the world, so the server makes it anew. `keep_settings` leaves data packs and per-world settings.
pub async fn clear(node: &Node, server: &Server, folders: &[String], keep_settings: bool) -> Result<(), client::Error> {
    let mut whole = BTreeSet::new();
    for folder in folders {
        let entries = if keep_settings {
            files::list(node, server, &format!("/{folder}")).await?
        } else {
            Vec::new()
        };
        let (kept, deleted): (Vec<String>, Vec<String>) = entries
            .into_iter()
            .map(|file| file.name)
            .partition(|name| SETTINGS.contains(&name.as_str()));
        if kept.is_empty() {
            whole.insert(folder.clone());
        } else if !deleted.is_empty() {
            files::delete(node, server, &format!("/{folder}"), &deleted).await?;
        }
    }
    if whole.is_empty() {
        return Ok(());
    }

    files::delete(node, server, "/", &whole.into_iter().collect::<Vec<_>>()).await
}

/// The folders of a world that's really there.
pub async fn folders_of(node: &Node, server: &Server, root: &Root, name: &str) -> laravel::Result<Vec<String>> {
    let found = find(node, server, root)
        .await
        .map_err(|error| files::error(node, server, error))?;
    if !found.iter().any(|(world, _)| world == name) {
        return Err(laravel::abort_with(404, "The server has no such world any more."));
    }

    Ok(if name.contains('/') {
        vec![name.to_owned()]
    } else {
        root.folders(name)
    })
}

fn task_key(server: &Server) -> String {
    format!("worlds:task:{}", server.id)
}

fn busy_key(server: &Server) -> String {
    format!("worlds:busy:{}", server.id)
}

/// Refuses while a world is being unpacked or packed.
pub async fn check_idle(server: &Server) -> laravel::Result<()> {
    if cache::has(&busy_key(server)).await? {
        Err(busy())
    } else {
        Ok(())
    }
}

fn busy() -> laravel::Error {
    laravel::abort_with(
        409,
        "A world is being imported or packed on this server. Wait until that's done.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn world_names_stay_in_the_root() {
        for name in ["world", "My World 2", "a.b-c_d"] {
            assert!(is_world_name(name), "{name}");
        }
        for name in [
            "",
            ".hidden",
            "..",
            "a/b",
            "a\\b",
            " a",
            "a.",
            "a\nb",
            "world_nether",
            "world_the_end",
            "wörld",
        ] {
            assert!(!is_world_name(name), "{name}");
        }
    }

    #[test]
    fn only_archives_wings_can_unpack_are_offered() {
        assert!(is_archive("World.ZIP"));
        assert!(is_archive("a.tar.gz"));
        assert!(!is_archive("server.jar"));
    }
}
