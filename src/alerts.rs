//! Emails about things going wrong: a server that stopped by itself, a full disk, a failed backup, a node that
//! doesn't answer. Also about updates, for those who want it. Each user picks which ones they get. Server emails go to the owner, node emails to root admins.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use laravel::db::{self, Json};
use laravel::prelude::*;
use laravel::str::Uuid;
use laravel::time::Timestamp;
use serde::Serialize;
use utoipa::ToSchema;

use crate::activity::Subject;
use crate::config::frontend::frontend_url;
use crate::crashes::{self, Crash, CrashKind};
use crate::mail::{self, AlertEmail};
use crate::models::{ActivityLog, ActivityLogSubject, Node, Server, ServerTransfer, User};
use crate::wings::ServerDetails;
use crate::workloads::Capability;

/// Wings sends what people did in the console once a minute, so whether a server was asked to stop is only known
/// some time after it has.
const WAIT_FOR_ACTIVITY: i64 = 2 * 60;
/// A big server can take minutes to stop once it's asked to.
const ASKED_BEFORE: i64 = 10 * 60;
/// One that keeps crashing sends one email in this time.
const QUIET_FOR: i64 = 60 * 60;
/// Anything older than this says nothing about what happened in between.
const STILL_FRESH: i64 = 3 * 60;
const NODE_GONE_AFTER: i64 = 3 * 60;
/// How long reading a crash report may hold up the check of the other servers.
const CAUSE_PATIENCE: Duration = Duration::from_secs(15);

/// Percent of a server's disk limit. It has to go below the second one before there's another email.
const DISK_FULL: i64 = 90;
const DISK_FINE: i64 = 80;

const ROWS_AT_ONCE: usize = 1000;

/// How many updates an email names for each server.
const MAX_NAMES: usize = 15;

/// What makes a server stop, besides the power buttons.
const STOPPING_EVENTS: [&str; 7] = [
    "server:power.stop",
    "server:power.restart",
    "server:power.kill",
    "server:power.start",
    "server:settings.reinstall",
    "server:backup.restore",
    "server:modpack.install",
];

/// Which emails a user gets.
#[laravel::input]
#[validate(authenticated)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, ToSchema)]
pub struct AlertSettings {
    /// One of their servers stopped or restarted without being asked to.
    #[serde(default = "on")]
    pub server_stopped: bool,
    /// One of their servers has used nearly all of its disk space.
    #[serde(default = "on")]
    pub disk_full: bool,
    #[serde(default = "on")]
    pub backup_failed: bool,
    /// A node doesn't answer, or does again. Only root admins get these.
    #[serde(default = "on")]
    pub node_offline: bool,
    /// There are new versions of plugins, mods or modpacks on their servers, at most once a day. Off until they turn
    /// it on, since nothing is wrong.
    #[serde(default)]
    pub updates_available: bool,
}

fn on() -> bool {
    true
}

impl Default for AlertSettings {
    fn default() -> Self {
        Self {
            server_stopped: true,
            disk_full: true,
            backup_failed: true,
            node_offline: true,
            updates_available: false,
        }
    }
}

impl User {
    pub fn alert_settings(&self) -> AlertSettings {
        self.alerts.as_ref().map(|alerts| alerts.0.clone()).unwrap_or_default()
    }
}

/// Whether a console command stops the server.
pub fn stops(command: &str) -> bool {
    let first = command.trim().trim_start_matches('/').split_whitespace().next();
    first.is_some_and(|word| ["stop", "end", "shutdown", "restart", "quit", "exit"].contains(&word))
}

#[derive(Clone, db::FromRow)]
struct ServerWatch {
    server_id: u64,
    running: bool,
    uptime: i64,
    seen_at: Timestamp,
    stopped_at: Option<Timestamp>,
    alerted_at: Option<Timestamp>,
    disk_full: bool,
}

#[derive(db::FromRow)]
struct NodeWatch {
    node_id: u64,
    unreachable_since: Timestamp,
    alerted: bool,
}

/// What a node's Wings said about its servers, or nothing when it didn't answer.
pub type Report = (Node, Option<HashMap<Uuid, ServerDetails>>);

/// Compares every server and node with how they were a minute ago, and emails about what went wrong.
pub async fn watch(reports: &[Report], at: Timestamp) -> laravel::Result<()> {
    watch_nodes(reports, at).await?;

    let mut previous: HashMap<u64, ServerWatch> =
        db::query!("SELECT server_id, running, uptime, seen_at, stopped_at, alerted_at, disk_full FROM server_watches")
            .select_as::<ServerWatch>()
            .await?
            .into_iter()
            .map(|watch| (watch.server_id, watch))
            .collect();

    // A move to another node stops the server, on purpose.
    let moving: HashSet<u64> = ServerTransfer::query()
        .filter(ServerTransfer::successful.is_null() | ServerTransfer::updated_at.ge(at - ASKED_BEFORE.seconds()))
        .pluck(ServerTransfer::server_id)
        .await?
        .into_iter()
        .collect();

    let mut watches = Vec::new();
    for (node, details) in reports {
        let Some(details) = details else { continue };
        let servers = Server::query()
            .filter(Server::node_id.eq(node.id))
            .with((Server::owner, Server::egg))
            .get()
            .await?;
        for server in servers {
            let Some(details) = details.get(&server.uuid) else {
                continue;
            };
            watches.push(
                watch_server(
                    node,
                    &server,
                    details,
                    previous.remove(&server.id),
                    moving.contains(&server.id),
                    at,
                )
                .await?,
            );
        }
    }

    for watches in watches.chunks(ROWS_AT_ONCE) {
        db::query!(
            "INSERT INTO server_watches (server_id, running, uptime, seen_at, stopped_at, alerted_at, disk_full) \
             VALUES {...watches(server_id, running, uptime, seen_at, stopped_at, alerted_at, disk_full)} \
             ON CONFLICT (server_id) DO UPDATE SET running = excluded.running, uptime = excluded.uptime, \
                 seen_at = excluded.seen_at, stopped_at = excluded.stopped_at, alerted_at = excluded.alerted_at, \
                 disk_full = excluded.disk_full"
        )
        .statement()
        .await?;
    }

    Ok(())
}

async fn watch_server(
    node: &Node,
    server: &Server,
    details: &ServerDetails,
    previous: Option<ServerWatch>,
    moving: bool,
    at: Timestamp,
) -> laravel::Result<ServerWatch> {
    let settings = server.owner.alert_settings();
    let uptime = details.utilization.uptime;
    let running = details.state != "offline";
    // Installing, restoring a backup or suspended, which all stop it on purpose.
    let busy = server.status.is_some() || moving;
    let before = previous
        .as_ref()
        .filter(|watch| seconds_between(watch.seen_at, at) <= STILL_FRESH);

    // Wings starts a crashed server again at once, which only shows as a shorter uptime.
    let dropped = before.is_some_and(|watch| watch.running && (!running || uptime < watch.uptime));
    let mut stopped_at = before
        .and_then(|watch| watch.stopped_at)
        .or(dropped.then_some(at))
        .filter(|_| !busy);
    let mut alerted_at = previous.as_ref().and_then(|watch| watch.alerted_at);

    if let Some(stopped) = stopped_at
        && seconds_between(stopped, at) >= WAIT_FOR_ACTIVITY
    {
        stopped_at = None;
        let quiet = alerted_at.is_some_and(|alerted| seconds_between(alerted, at) < QUIET_FOR);
        if settings.server_stopped && !quiet && !was_asked(server, stopped).await? {
            let cause = crash_cause(node, server, running, stopped).await;
            send(&server.owner, server_stopped(server, running, cause)?).await;
            alerted_at = Some(at);
        }
    }

    let was_full = previous.as_ref().is_some_and(|watch| watch.disk_full);
    let percent = disk_percent(server, details);
    let disk_full = percent.is_some_and(|percent| percent >= if was_full { DISK_FINE } else { DISK_FULL });
    if let Some(percent) = percent.filter(|_| disk_full && !was_full && settings.disk_full) {
        send(&server.owner, server_disk_full(server, percent)?).await;
    }

    Ok(ServerWatch {
        server_id: server.id,
        running: running && !busy,
        uptime,
        seen_at: at,
        stopped_at,
        alerted_at,
        disk_full,
    })
}

/// Why the server stopped, for one whose crashes the panel can read. The email goes out without it if that fails.
async fn crash_cause(node: &Node, server: &Server, running: bool, stopped: Timestamp) -> Option<Crash> {
    if !server.capabilities().contains(&Capability::Crashes) {
        return None;
    }
    // The report is written before it stops, and noticed up to a few minutes after.
    let since = stopped - STILL_FRESH.seconds();
    let diagnosis = crashes::diagnose(node, server, running, since, Some(stopped));
    match tokio::time::timeout(CAUSE_PATIENCE, diagnosis).await {
        Ok(Ok(crash)) => crash.filter(|crash| crash.kind != CrashKind::Unknown),
        Ok(Err(error)) => {
            tracing::debug!(server = server.id, %error, "couldn't read why the server crashed");
            None
        }
        Err(_) => None,
    }
}

fn seconds_between(from: Timestamp, to: Timestamp) -> i64 {
    to.as_second() - from.as_second()
}

/// How much of its limit the server uses. `None` without a limit.
fn disk_percent(server: &Server, details: &ServerDetails) -> Option<i64> {
    let limit = i64::try_from(server.disk)
        .ok()?
        .checked_mul(1024 * 1024)
        .filter(|limit| *limit > 0)?;

    Some(details.utilization.disk_bytes.saturating_mul(100) / limit)
}

/// Whether someone stopped or restarted the server around `stopped`.
async fn was_asked(server: &Server, stopped: Timestamp) -> laravel::Result<bool> {
    // Reinstalled so quickly that it was never seen installing.
    if server
        .installed_at
        .is_some_and(|installed| installed >= stopped - ASKED_BEFORE.seconds())
    {
        return Ok(true);
    }
    let entries = ActivityLog::query()
        .filter(
            ActivityLog::created_at.ge(stopped - ASKED_BEFORE.seconds())
                & ActivityLog::subjects.exists_where(
                    ActivityLogSubject::subject_type.eq(Server::TYPE) & ActivityLogSubject::subject_id.eq(server.id),
                ),
        )
        .get()
        .await?;

    Ok(entries.iter().any(|entry| {
        STOPPING_EVENTS.contains(&entry.event.as_str())
            || (entry.event == "server:console.command" && entry.properties["command"].as_str().is_some_and(stops))
    }))
}

async fn watch_nodes(reports: &[Report], at: Timestamp) -> laravel::Result<()> {
    let known: HashMap<u64, NodeWatch> = db::query!("SELECT node_id, unreachable_since, alerted FROM node_watches")
        .select_as::<NodeWatch>()
        .await?
        .into_iter()
        .map(|watch| (watch.node_id, watch))
        .collect();

    let (mut gone, mut back) = (Vec::new(), Vec::new());
    for (node, details) in reports {
        let watch = known.get(&node.id);
        // Nobody needs an email about a node they're working on.
        if details.is_some() || node.maintenance_mode {
            if let Some(watch) = watch {
                db::query!("DELETE FROM node_watches WHERE node_id = {node.id}")
                    .delete()
                    .await?;
                if watch.alerted && details.is_some() {
                    back.push((node, seconds_between(watch.unreachable_since, at)));
                }
            }
            continue;
        }
        match watch {
            None => {
                db::query!(
                    "INSERT INTO node_watches (node_id, unreachable_since) VALUES ({node.id}, {at}) \
                     ON CONFLICT DO NOTHING"
                )
                .statement()
                .await?;
            }
            Some(watch) if !watch.alerted && seconds_between(watch.unreachable_since, at) >= NODE_GONE_AFTER => {
                db::query!("UPDATE node_watches SET alerted = true WHERE node_id = {node.id}")
                    .update()
                    .await?;
                gone.push(node);
            }
            Some(_) => {}
        }
    }
    if gone.is_empty() && back.is_empty() {
        return Ok(());
    }

    let admins: Vec<User> = User::query()
        .filter(User::root_admin.eq(true))
        .get()
        .await?
        .into_iter()
        .filter(|admin| admin.alert_settings().node_offline)
        .collect();
    for admin in &admins {
        // One email, since every node goes at once when it's the panel that has no network.
        if !gone.is_empty() {
            send(admin, nodes_gone(&gone)?).await;
        }
        for (node, seconds) in &back {
            send(admin, node_back(node, *seconds)?).await;
        }
    }

    Ok(())
}

/// Tells the server's owner that a backup didn't work.
pub async fn backup_failed(server: &Server, name: Option<&str>) -> laravel::Result<()> {
    let owner = User::find_or_fail(server.owner_id).await?;
    if !owner.alert_settings().backup_failed {
        return Ok(());
    }
    let what = match name {
        Some(name) => format!(
            "The backup “{name}” of {} didn't finish, so it can't be restored.",
            server.name
        ),
        None => format!("A scheduled backup of {} couldn't be started.", server.name),
    };
    send(
        &owner,
        AlertEmail {
            subject: format!("A backup of {} failed", server.name),
            lines: vec![
                what,
                "The server's or the node's disk may be full, or the backup limit reached. Older backups are still there."
                    .to_owned(),
            ],
            button: "Open backups".to_owned(),
            url: server_url(server, "/backups")?,
            settings_url: settings_url()?,
        },
    )
    .await;

    Ok(())
}

/// Tells a user what the daily check found: each server's name, with the names of what can be updated.
pub async fn updates_found(owner: &User, servers: &[(String, Vec<String>)]) -> laravel::Result<()> {
    if !owner.alert_settings().updates_available {
        return Ok(());
    }
    let count: usize = servers.iter().map(|(_, names)| names.len()).sum();
    let mut lines = vec!["The panel found new versions of these:".to_owned()];
    lines.extend(servers.iter().map(|(server, names)| {
        let listed = names.iter().take(MAX_NAMES).cloned().collect::<Vec<_>>().join(", ");
        match names.len().saturating_sub(MAX_NAMES) {
            0 => format!("{server}: {listed}"),
            more => format!("{server}: {listed} and {more} more"),
        }
    }));
    send(
        owner,
        AlertEmail {
            subject: if count == 1 {
                format!("An update for {} is available", servers[0].0)
            } else {
                format!("{count} updates are available")
            },
            lines,
            button: "Open updates".to_owned(),
            url: frontend_url("/updates", &[])?,
            settings_url: settings_url()?,
        },
    )
    .await;

    Ok(())
}

fn server_stopped(server: &Server, running: bool, cause: Option<Crash>) -> laravel::Result<AlertEmail> {
    let (subject, line) = if running {
        (
            format!("{} restarted by itself", server.name),
            format!(
                "{} went down and is running again. Nobody restarted it from the panel, so it probably crashed.",
                server.name
            ),
        )
    } else {
        (
            format!("{} stopped", server.name),
            format!(
                "{} isn't running any more. Nobody stopped it from the panel, so it probably crashed.",
                server.name
            ),
        )
    };

    let lines = match cause {
        Some(cause) => vec![
            line,
            format!("{} {}", cause.summary, cause.advice),
            "You won't get another email about this for an hour.".to_owned(),
        ],
        None => vec![
            line,
            "The end of its log usually says why. You won't get another email about this for an hour.".to_owned(),
        ],
    };

    Ok(AlertEmail {
        subject,
        lines,
        button: "Open console".to_owned(),
        url: server_url(server, "")?,
        settings_url: settings_url()?,
    })
}

fn server_disk_full(server: &Server, percent: i64) -> laravel::Result<AlertEmail> {
    Ok(AlertEmail {
        subject: format!("{} is almost out of disk space", server.name),
        lines: vec![
            format!("{} has used {percent}% of its disk space.", server.name),
            "A server that runs out is stopped and can't save anything. Delete what it doesn't need, like old logs, \
             or ask for more space."
                .to_owned(),
        ],
        button: "Open files".to_owned(),
        url: server_url(server, "/files")?,
        settings_url: settings_url()?,
    })
}

fn nodes_gone(nodes: &[&Node]) -> laravel::Result<AlertEmail> {
    let names: Vec<&str> = nodes.iter().map(|node| node.name.as_str()).collect();
    let subject = match names.as_slice() {
        [name] => format!("Node {name} isn't answering"),
        _ => format!("{} nodes aren't answering", names.len()),
    };

    Ok(AlertEmail {
        subject,
        lines: vec![
            format!(
                "The panel hasn't reached Wings for a few minutes on: {}.",
                names.join(", ")
            ),
            "Servers there may still be running, but they can't be managed. You'll get an email when it's back."
                .to_owned(),
        ],
        button: "Open nodes".to_owned(),
        url: frontend_url("/admin/nodes", &[])?,
        settings_url: settings_url()?,
    })
}

fn node_back(node: &Node, seconds: i64) -> laravel::Result<AlertEmail> {
    let minutes = (seconds / 60).max(1);

    Ok(AlertEmail {
        subject: format!("Node {} is back", node.name),
        lines: vec![format!(
            "The panel can reach Wings on {} again. It was gone for {} minute{}.",
            node.name,
            minutes,
            if minutes == 1 { "" } else { "s" }
        )],
        button: "Open nodes".to_owned(),
        url: frontend_url("/admin/nodes", &[])?,
        settings_url: settings_url()?,
    })
}

fn server_url(server: &Server, page: &str) -> laravel::Result<String> {
    frontend_url(&format!("/server/{}{page}", server.short_id), &[])
}

fn settings_url() -> laravel::Result<String> {
    frontend_url("/account", &[])
}

/// Queues the email. One that can't be queued doesn't keep the others from going out.
async fn send(user: &User, email: AlertEmail) {
    if let Err(error) = mail::queue(user, email).await {
        tracing::warn!(user = user.id, ?error, "couldn't queue an alert email");
    }
}

pub async fn save_settings(user: &User, settings: AlertSettings) -> laravel::Result<()> {
    User::query()
        .filter(User::id.eq(user.id))
        .update()
        .alerts(Some(Json(settings)))
        .await?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::stops;

    #[test]
    fn stop_commands_are_known_from_others() {
        for command in ["stop", " /stop ", "restart now", "end"] {
            assert!(stops(command), "{command}");
        }
        for command in ["", "say stop", "stopsound @a", "/list"] {
            assert!(!stops(command), "{command}");
        }
    }
}
