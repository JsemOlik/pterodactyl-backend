//! Looks for newer versions of the plugins, mods and modpacks the panel put on servers. Asking every site takes a
//! while, so what's found is kept next to what's installed: once a day for every server, and when somebody asks.

use std::collections::HashMap;

use laravel::db::Json;
use laravel::stream::{self, StreamExt};
use laravel::time::Timestamp;

use crate::addons::{self, AddonChannel, AddonFolder, AddonVersion, Target, detect};
use crate::alerts;
use crate::models::{Node, Server, ServerAddon, ServerModpack, ServerTransfer, User};
use crate::modpacks;
use crate::wings::files;

/// The sites limit how often they can be asked.
const SERVERS_AT_ONCE: usize = 2;
const ADDONS_AT_ONCE: usize = 4;

#[derive(Default)]
pub struct Checked {
    /// Names of what has a newer version that the check before this one didn't find.
    pub new: Vec<String>,
    /// Names of what couldn't be checked.
    pub failed: Vec<String>,
}

/// Where in `versions`, newest first, the one to update to is. Each has an id, a channel, and whether it can be
/// installed.
fn newer(versions: &[(&str, AddonChannel, bool)], installed: &str) -> Option<usize> {
    let current = versions.iter().position(|(id, ..)| *id == installed);
    // Whoever runs a beta gets newer betas too.
    let channel = current.map_or(AddonChannel::Release, |at| versions[at].1);
    let latest = versions
        .iter()
        .position(|(_, kind, usable)| *usable && *kind <= channel)
        .or_else(|| versions.iter().position(|(.., usable)| *usable))?;

    // One that isn't listed is older than the list goes, or for another game version.
    current.is_none_or(|at| latest < at).then_some(latest)
}

/// Checks everything the panel put on the server. `server` needs its egg and variables.
pub async fn check(node: &Node, server: &Server) -> laravel::Result<Checked> {
    let mut checked = Checked::default();
    check_modpack(server, &mut checked).await?;

    let rows = ServerAddon::query()
        .filter(ServerAddon::server_id.eq(server.id))
        .order_by(ServerAddon::name)
        .get()
        .await?;
    if rows.is_empty() {
        return Ok(checked);
    }
    let failed = |error| files::error(node, server, error);
    let detected = detect::detect(node, server).await.map_err(failed)?;
    let root = files::list(node, server, "/").await.map_err(failed)?;
    let mut present = Vec::new();
    for folder in [AddonFolder::Plugins, AddonFolder::Mods] {
        // Wings fails on a folder that isn't there.
        if root.iter().any(|file| file.directory && file.name == folder.name()) {
            let listed = files::list(node, server, &format!("/{}", folder.name()))
                .await
                .map_err(failed)?;
            present.extend(listed.into_iter().map(|file| (folder, file.name)));
        }
    }

    // What's in the files wins over what it was installed for, since the server may run another version by now.
    let target = |addon: &ServerAddon| {
        let loader = detected
            .loader
            .filter(|loader| loader.folder() == addon.folder)
            .or(addon.loader)?;
        let version = detected.game_version.clone().or_else(|| addon.game_version.clone());
        // Without a version, it could be one for another version of the game.
        (loader.is_proxy() || version.is_some()).then(|| Target::new(loader, version))
    };
    let looked_up: Vec<(ServerAddon, Option<Target>)> = rows
        .iter()
        .map(|addon| {
            let there = present
                .iter()
                .any(|(folder, file)| *folder == addon.folder && *file == addon.file);
            (addon.clone(), target(addon).filter(|_| there))
        })
        .collect();
    let found: Vec<_> = stream::iter(looked_up)
        .map(async |(addon, target)| {
            let versions = match &target {
                Some(target) => addons::versions(addon.provider, target, &addon.project_id).await,
                None => Ok(Vec::new()),
            };
            (addon, target, versions)
        })
        .buffered(ADDONS_AT_ONCE)
        .collect()
        .await;

    for (addon, target, versions) in found {
        let versions = match versions {
            Ok(versions) => versions,
            Err(error) => {
                tracing::warn!(
                    server = server.id,
                    addon = addon.name,
                    ?error,
                    "couldn't check for an update"
                );
                checked.failed.push(addon.name.clone());
                continue;
            }
        };
        let listed: Vec<_> = versions
            .iter()
            .map(|version| (version.id.as_str(), version.channel, version.file.is_some()))
            .collect();
        let latest = newer(&listed, &addon.version_id).map(|at| &versions[at]);
        if latest.is_some_and(|latest| Some(&latest.id) != addon.latest_version_id.as_ref()) {
            checked.new.push(addon.name.clone());
        }
        let needs = latest.map(|latest| {
            let installed = versions.iter().find(|version| version.id == addon.version_id);
            Json(new_needs(latest, installed, &addon, &rows))
        });
        let (loader, game_version) = target.map_or_else(
            || (addon.loader, addon.game_version.clone()),
            |target| (Some(target.loader), target.game_version),
        );
        // Only if it's still the version that was looked at: somebody may have updated it meanwhile.
        ServerAddon::query()
            .filter(ServerAddon::id.eq(addon.id) & ServerAddon::version_id.eq(&addon.version_id))
            .update()
            .loader(loader)
            .game_version(game_version)
            .latest_version_id(latest.map(|latest| latest.id.clone()))
            .latest_version_name(latest.map(|latest| latest.name.clone()))
            .latest_needs(needs)
            .checked_at(Some(Timestamp::now()))
            .await?;
    }

    Ok(checked)
}

/// What `latest` needs that neither the installed version needed nor the panel put on the server.
fn new_needs(
    latest: &AddonVersion,
    installed: Option<&AddonVersion>,
    addon: &ServerAddon,
    rows: &[ServerAddon],
) -> Vec<String> {
    let known = |id: &String| {
        rows.iter()
            .any(|row| row.provider == addon.provider && row.project_id == *id)
    };
    latest
        .dependencies
        .iter()
        .filter(|needed| !needed.project_id.as_ref().is_some_and(known))
        .filter(|needed| {
            !installed.is_some_and(|installed| {
                installed
                    .dependencies
                    .iter()
                    .any(|had| had.project_id == needed.project_id && had.name == needed.name)
            })
        })
        .map(|needed| needed.name.clone())
        .collect()
}

async fn check_modpack(server: &Server, checked: &mut Checked) -> laravel::Result<()> {
    let Some(pack) = ServerModpack::first_where(ServerModpack::server_id.eq(server.id)).await? else {
        return Ok(());
    };
    let versions = match modpacks::versions(pack.provider, &pack.project_id).await {
        Ok(versions) => versions,
        Err(error) => {
            tracing::warn!(
                server = server.id,
                modpack = pack.name,
                ?error,
                "couldn't check for an update"
            );
            checked.failed.push(pack.name);
            return Ok(());
        }
    };
    // Worlds often don't survive a move to another version of the game, so that's left to whoever picks it by hand.
    let listed: Vec<_> = versions
        .iter()
        .map(|version| {
            let same_game = version.game_versions.contains(&pack.game_version);
            (version.id.as_str(), version.channel, same_game)
        })
        .collect();
    let latest = newer(&listed, &pack.version_id).map(|at| &versions[at]);
    if latest.is_some_and(|latest| Some(&latest.id) != pack.latest_version_id.as_ref()) {
        checked.new.push(pack.name);
    }
    ServerModpack::query()
        .filter(ServerModpack::id.eq(pack.id) & ServerModpack::version_id.eq(&pack.version_id))
        .update()
        .latest_version_id(latest.map(|latest| latest.id.clone()))
        .latest_version_name(latest.map(|latest| latest.name.clone()))
        .checked_at(Some(Timestamp::now()))
        .await?;

    Ok(())
}

/// Checks every server that can be used, and emails their owners about what's new. Called daily by the scheduler.
pub async fn check_all() -> laravel::Result<()> {
    let mut ids = ServerAddon::query().pluck(ServerAddon::server_id).await?;
    ids.extend(ServerModpack::query().pluck(ServerModpack::server_id).await?);
    ids.sort_unstable();
    ids.dedup();
    let moving = ServerTransfer::query()
        .filter(ServerTransfer::successful.is_null())
        .pluck(ServerTransfer::server_id)
        .await?;
    ids.retain(|id| !moving.contains(id));

    let found: Vec<_> = stream::iter(ids)
        .map(async |id| match check_one(id).await {
            Ok(found) => found,
            Err(error) => {
                tracing::warn!(server = id, ?error, "couldn't check a server for updates");
                None
            }
        })
        .buffered(SERVERS_AT_ONCE)
        .collect()
        .await;

    let mut owners: HashMap<u64, Vec<(String, Vec<String>)>> = HashMap::new();
    for (owner, server, names) in found.into_iter().flatten() {
        owners.entry(owner).or_default().push((server, names));
    }
    for (owner, servers) in owners {
        if let Some(owner) = User::find(owner).await? {
            alerts::updates_found(&owner, &servers).await?;
        }
    }

    Ok(())
}

/// The owner, name and new updates of a server, when it can be used and has any.
async fn check_one(id: u64) -> laravel::Result<Option<(u64, String, Vec<String>)>> {
    let server = crate::http::handlers::servers::with_variables(id).await?;
    let node = Node::find_or_fail(server.node_id).await?;
    if server.status.is_some() || node.maintenance_mode {
        return Ok(None);
    }
    let checked = check(&node, &server).await?;

    Ok((!checked.new.is_empty()).then_some((server.owner_id, server.name, checked.new)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_update_is_newer_and_at_least_as_stable() {
        use AddonChannel::{Alpha, Beta, Release};
        let versions = [
            ("alpha", Alpha, true),
            ("beta", Beta, true),
            ("blocked", Release, false),
            ("new", Release, true),
            ("old-beta", Beta, true),
            ("old", Release, true),
        ];
        for (installed, update) in [
            ("old", Some("new")),
            ("new", None),
            ("old-beta", Some("beta")),
            ("beta", None),
            ("alpha", None),
            ("unlisted", Some("new")),
        ] {
            assert_eq!(
                newer(&versions, installed).map(|at| versions[at].0),
                update,
                "{installed}"
            );
        }
        assert_eq!(newer(&[("a", Beta, true)], "unlisted"), Some(0));
        assert_eq!(newer(&[], "a"), None);
    }
}
