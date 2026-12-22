//! Unpacks archives into worlds, and packs worlds into archives. Both can take many minutes, longer than a browser or
//! a proxy waits, so they run in the background and leave how they went in the cache.

use std::collections::VecDeque;

use laravel::cache;
use laravel::prelude::*;
use laravel::str::Uuid;
use laravel::task;
use laravel::time::Timestamp;

use super::{DIMENSIONS, MARKER, WorldTask, WorldTaskKind, WorldTaskState, busy_key, task_key};
use crate::activity::Activity;
use crate::models::{Node, Server};
use crate::wings::files::{self, FileObject, Rename};

/// How deep in the archive a world may be, and how many folders to look for it in.
const MAX_DEPTH: usize = 4;
const MAX_FOLDERS: usize = 300;

/// Starts `work` for the server, unless something else is still going. `activity` is recorded if it works.
async fn start<F>(
    server: &Server,
    kind: WorldTaskKind,
    world: &str,
    activity: Activity,
    work: F,
) -> laravel::Result<WorldTask>
where
    F: Future<Output = laravel::Result<Option<String>>> + Send + 'static,
{
    let (busy, key) = (busy_key(server), task_key(server));
    // Longer than Wings gets, so it only runs out when the panel was stopped in the middle.
    if !cache::add(&busy, true, 35.minutes()).await? {
        return Err(super::busy());
    }
    let mut state = WorldTask {
        id: Uuid::new_v4().to_string(),
        kind,
        state: WorldTaskState::Running,
        world: world.to_owned(),
        file: None,
        error: None,
    };
    cache::put(&key, state.clone(), 35.minutes()).await?;
    let started = state.clone();

    task::background(async move {
        match work.await {
            Ok(file) => {
                state.state = WorldTaskState::Done;
                state.file = file;
            }
            Err(error) => {
                tracing::warn!(world = state.world, ?error, "a world couldn't be imported or packed");
                state.state = WorldTaskState::Failed;
                // Anything else is the panel's own trouble, and nothing for whoever reads this.
                state.error = Some(if error.status().is_server_error() && error.status() != 502 {
                    "Something went wrong in the panel. Try again.".to_owned()
                } else {
                    error.to_string()
                });
            }
        }
        let worked = state.state == WorldTaskState::Done;
        cache::put(&key, state, 10.minutes()).await?;
        cache::forget(&busy).await?;
        if worked {
            activity.log().await?;
        }

        Ok(())
    })?;

    Ok(started)
}

/// Packs the world's folders into a new archive in the server's root.
pub async fn export(
    node: Node,
    server: Server,
    world: &str,
    folders: Vec<String>,
    activity: Activity,
) -> laravel::Result<WorldTask> {
    let label = world.rsplit('/').next().unwrap_or(world).to_owned();
    let (owned_node, owned_server) = (node, server.clone());

    start(&server, WorldTaskKind::Export, world, activity, async move {
        let (node, server) = (&owned_node, &owned_server);
        let failed = |error| files::error(node, server, error);
        let archive = files::compress(node, server, "/", &folders).await.map_err(failed)?;
        let name = format!("{label} {}.tar.gz", Timestamp::now().strftime("%Y-%m-%d %H.%M.%S"));
        let renamed = Rename {
            from: &archive.name,
            to: &name,
        };
        files::rename(node, server, "/", &[renamed]).await.map_err(failed)?;

        Ok(Some(name))
    })
    .await
}

/// Unpacks `archive`, in the server's root, and puts the world in it in the root as `name`.
pub async fn import(
    node: Node,
    server: Server,
    archive: String,
    name: String,
    delete_archive: bool,
    activity: Activity,
) -> laravel::Result<WorldTask> {
    let (owned_node, owned_server, world) = (node, server.clone(), name.clone());

    start(&server, WorldTaskKind::Import, &world, activity, async move {
        let (node, server) = (&owned_node, &owned_server);
        let failed = |error| files::error(node, server, error);
        // Unpacked on the side, so whatever else is in there can't replace the server's files.
        let folder = format!(".world-import-{}", Uuid::new_v4().simple());
        files::create_directory(node, server, "/", &folder)
            .await
            .map_err(failed)?;

        let inside = format!("{folder}/{archive}");
        let result = async {
            files::rename(
                node,
                server,
                "/",
                &[Rename {
                    from: &archive,
                    to: &inside,
                }],
            )
            .await
            .map_err(failed)?;
            let unpacked = files::decompress(node, server, &format!("/{folder}"), &archive).await;
            // Back first, whatever happened, so it's never lost with the folder.
            files::rename(
                node,
                server,
                "/",
                &[Rename {
                    from: &inside,
                    to: &archive,
                }],
            )
            .await
            .map_err(failed)?;
            unpacked.map_err(|error| {
                tracing::warn!(server = server.id, %error, "Wings couldn't unpack a world");
                laravel::abort_with(
                    422,
                    "The archive couldn't be unpacked. It may be damaged, or the server's disk may be full.",
                )
            })?;
            place(node, server, &folder, &name).await
        }
        .await;

        // Unless the archive itself was the world, there's something left of it. If moving the archive back failed,
        // it's still in there.
        let left = files::list(node, server, "/").await.map_err(failed)?;
        let lost = !left.iter().any(|file| file.name == archive);
        if !lost && left.iter().any(|file| file.name == folder) {
            files::delete(node, server, "/", std::slice::from_ref(&folder))
                .await
                .map_err(failed)?;
        }
        result?;
        // The world is there, which is what was asked for.
        if delete_archive && let Err(error) = files::delete(node, server, "/", std::slice::from_ref(&archive)).await {
            tracing::warn!(server = server.id, %error, "couldn't delete an imported world's archive");
        }

        Ok(None)
    })
    .await
}

/// Finds the world in the unpacked folder and moves it to the root.
async fn place(node: &Node, server: &Server, folder: &str, name: &str) -> laravel::Result<()> {
    let found = find(node, server, folder).await?;
    let is_dimension = |path: &str| {
        DIMENSIONS.iter().any(|dimension| {
            path.strip_suffix(dimension)
                .is_some_and(|world| found.iter().any(|other| other == world))
        })
    };
    let worlds: Vec<&String> = found.iter().filter(|path| !is_dimension(path)).collect();
    let world = match worlds.as_slice() {
        [world] => *world,
        [] => {
            return Err(laravel::abort_with(
                422,
                "There's no Minecraft world in that archive. It needs a folder with a level.dat file in it.",
            ));
        }
        _ => {
            let names: Vec<&str> = worlds
                .iter()
                .take(5)
                .map(|path| path.rsplit('/').next().unwrap_or(path))
                .collect();
            return Err(laravel::abort_with(
                422,
                format!(
                    "There's more than one world in that archive: {}. Import them one at a time.",
                    names.join(", ")
                ),
            ));
        }
    };

    let moves: Vec<(String, String)> = std::iter::once((world.clone(), name.to_owned()))
        .chain(
            DIMENSIONS
                .iter()
                .map(|dimension| (format!("{world}{dimension}"), format!("{name}{dimension}")))
                .filter(|(from, _)| found.contains(from)),
        )
        .collect();
    let renames: Vec<Rename> = moves.iter().map(|(from, to)| Rename { from, to }).collect();

    files::rename(node, server, "/", &renames)
        .await
        .map_err(|error| files::error(node, server, error))
}

/// The folders with a world in them, from the server's root.
async fn find(node: &Node, server: &Server, folder: &str) -> laravel::Result<Vec<String>> {
    let mut found = Vec::new();
    let mut waiting = VecDeque::from([(folder.to_owned(), 0)]);
    let mut seen = 0;
    while let Some((path, depth)) = waiting.pop_front() {
        seen += 1;
        if seen > MAX_FOLDERS {
            break;
        }
        let entries = files::list(node, server, &format!("/{path}"))
            .await
            .map_err(|error| files::error(node, server, error))?;
        let has = |name: &str, directory: bool| {
            entries
                .iter()
                .any(|file: &FileObject| file.directory == directory && file.name == name)
        };
        if has(MARKER, false) {
            if has("db", true) && !has("region", true) {
                return Err(laravel::abort_with(
                    422,
                    "That's a world from Minecraft: Bedrock Edition, which this server can't run.",
                ));
            }
            found.push(path);
        } else if depth < MAX_DEPTH {
            waiting.extend(
                entries
                    .iter()
                    .filter(|file| file.directory && !file.symlink && file.name != "__MACOSX")
                    .map(|file| (format!("{path}/{}", file.name), depth + 1)),
            );
        }
    }

    Ok(found)
}
