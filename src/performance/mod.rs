//! How well a Minecraft server keeps up, and what's likely to slow it down.

pub mod tps;

use std::sync::LazyLock;

use laravel::http::client;
use regex::Regex;
use serde::Serialize;
use utoipa::ToSchema;

use crate::crashes::clean;
use crate::models::{Node, Server};
use crate::wings::{self, ServerDetails, files};
use crate::worlds::properties;
use tps::{FULL, Reading};

/// A log above this isn't read.
const MAX_LOG: u64 = 8 * 1024 * 1024;
const MAX_PROPERTIES: u64 = 256 * 1024;
const MAX_SPIKES: usize = 50;

/// How long one tick may take: a twentieth of a second.
const TICK_MS: f64 = 1000.0 / FULL;

/// A moment the game stopped to catch up, as it wrote in its log.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, ToSchema)]
pub struct LagSpike {
    /// The time in the log, like `18:30:05`, by the server's own clock.
    pub time: String,
    /// How far behind it was.
    pub behind_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum LagKind {
    /// It uses all the CPU it may.
    CpuLimit,
    /// Every server together uses most of the machine.
    NodeBusy,
    Memory,
    /// How much of the world is loaded around each player.
    Distance,
    /// One world takes most of the time.
    World,
    /// Nothing the panel can see from outside, so something in the game.
    InGame,
}

/// Something that's likely to slow the server down.
#[derive(Clone, Debug, Serialize, ToSchema)]
pub struct LagCause {
    pub kind: LagKind,
    pub summary: String,
    /// What to do about it.
    pub advice: String,
}

impl LagCause {
    fn new(kind: LagKind, summary: String, advice: &str) -> Self {
        Self {
            kind,
            summary,
            advice: advice.to_owned(),
        }
    }
}

/// Whether the game falls behind, or is about to.
pub fn is_lagging(reading: &Reading) -> bool {
    reading.tps < FULL - 1.0 || reading.tick_ms.is_some_and(|ms| ms > TICK_MS * 0.9)
}

static SPIKE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?m)^\[[^\]\n]*?(\d{2}:\d{2}:\d{2})[^\n]*Can't keep up![^\n]*Running (\d+)ms")
        .expect("a valid pattern")
});

/// When the game fell behind since it last started, newest first.
pub async fn spikes(node: &Node, server: &Server) -> Result<Vec<LagSpike>, client::Error> {
    // Wings fails on a folder that isn't there, so it's looked for first.
    let root = files::list(node, server, "/").await?;
    if !root.iter().any(|file| file.directory && file.name == "logs") {
        return Ok(Vec::new());
    }
    let logs = files::list(node, server, "/logs").await?;
    if !logs.iter().any(|file| file.file && file.name == "latest.log") {
        return Ok(Vec::new());
    }
    let log = files::contents(node, server, "/logs/latest.log", MAX_LOG)
        .await?
        .unwrap_or_default();

    Ok(spikes_in(&clean(&String::from_utf8_lossy(&log))))
}

fn spikes_in(log: &str) -> Vec<LagSpike> {
    let mut spikes: Vec<LagSpike> = SPIKE
        .captures_iter(log)
        .filter_map(|found| {
            Some(LagSpike {
                time: found[1].to_owned(),
                behind_ms: found[2].parse().ok()?,
            })
        })
        .collect();
    spikes.reverse();
    spikes.truncate(MAX_SPIKES);
    spikes
}

/// What the panel can see of the server and its node.
struct Surroundings {
    details: ServerDetails,
    /// How much of the node's CPU all of its servers use, out of 1.
    node_load: Option<f64>,
    properties: Vec<u8>,
}

/// What's likely to be behind the reading, the most certain first.
pub async fn causes(node: &Node, server: &Server, reading: &Reading) -> Result<Vec<LagCause>, client::Error> {
    let mut servers = wings::all_server_details(node).await?;
    let total: f64 = servers.values().map(|details| details.utilization.cpu_absolute).sum();
    let Some(details) = servers.remove(&server.uuid) else {
        return Ok(Vec::new());
    };
    let node_load = wings::system_information(node)
        .await
        .ok()
        .filter(|system| system.cpu_count > 0)
        .map(|system| total / (f64::from(system.cpu_count) * 100.0));
    let root = files::list(node, server, "/").await?;
    let properties = if root.iter().any(|file| file.file && file.name == "server.properties") {
        files::contents(node, server, "/server.properties", MAX_PROPERTIES)
            .await?
            .unwrap_or_default()
    } else {
        Vec::new()
    };

    Ok(weigh(
        server,
        reading,
        &Surroundings {
            details,
            node_load,
            properties,
        },
    ))
}

fn weigh(server: &Server, reading: &Reading, around: &Surroundings) -> Vec<LagCause> {
    let mut causes = Vec::new();
    let usage = &around.details.utilization;

    let cpu_limit = f64::from(server.cpu);
    if cpu_limit > 0.0 && usage.cpu_absolute >= cpu_limit * 0.85 {
        causes.push(LagCause::new(
            LagKind::CpuLimit,
            format!("It uses {:.0}% of the {cpu_limit:.0}% CPU it may use.", usage.cpu_absolute),
            "Raise the server's CPU limit. The game needs a full thread (100%) for itself, and more for loading the world.",
        ));
    }
    if let Some(load) = around.node_load.filter(|load| *load >= 0.85) {
        causes.push(LagCause::new(
            LagKind::NodeBusy,
            format!("The servers on this node use {:.0}% of its CPU together.", load * 100.0),
            "Stop a server that nobody plays on, or move one to another node.",
        ));
    }
    let memory_limit = server.memory as f64 * 1024.0 * 1024.0;
    if memory_limit > 0.0 && usage.memory_bytes as f64 >= memory_limit * 0.95 {
        causes.push(LagCause::new(
            LagKind::Memory,
            format!(
                "It uses {:.0}% of its memory, so Java may keep stopping the game to free some.",
                usage.memory_bytes as f64 / memory_limit * 100.0
            ),
            "Give the server more memory, or take off plugins and mods you don't need.",
        ));
    }

    let whole: f64 = reading.worlds.iter().map(|world| world.tick_ms).sum();
    let slowest = reading
        .worlds
        .iter()
        .max_by(|a, b| a.tick_ms.total_cmp(&b.tick_ms))
        .filter(|world| reading.worlds.len() > 1 && world.tick_ms >= TICK_MS / 2.0 && world.tick_ms >= whole * 0.6);
    if let Some(world) = slowest {
        causes.push(LagCause::new(
            LagKind::World,
            format!(
                "{} takes {:.0} of the {TICK_MS:.0} ms there are for everything.",
                world.name, world.tick_ms
            ),
            "Look for big farms, many animals or running machines there.",
        ));
    }

    let distance = |key: &str| properties::get(&around.properties, key)?.trim().parse::<u32>().ok();
    let view = distance("view-distance").unwrap_or(10);
    // Older versions of the game have only the one.
    let simulation = distance("simulation-distance");
    if simulation.unwrap_or(view) >= 10 || view > 12 {
        let (name, advice) = match simulation {
            Some(simulation) => (
                format!("a simulation distance of {simulation} and a view distance of {view}"),
                "Set simulation-distance to 6 and view-distance to 8 in server.properties, and restart the server.",
            ),
            None => (
                format!("a view distance of {view}"),
                "Set view-distance to 6 or 8 in server.properties, and restart the server.",
            ),
        };
        causes.push(LagCause::new(
            LagKind::Distance,
            format!("The game keeps a large area running around each player, with {name}."),
            advice,
        ));
    }

    if causes.is_empty() {
        causes.push(LagCause::new(
            LagKind::InGame,
            "The server's limits and settings look fine, so it's likely something in the game.".to_owned(),
            "Usual suspects are big farms, many animals or items in one place, hoppers, new terrain being made, and a \
             plugin or mod.",
        ));
    }

    causes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spikes_come_from_the_log() {
        let log = "[12:00:00] [Server thread/INFO]: Done (5.1s)!\n\
            [12:30:05] [Server thread/WARN]: Can't keep up! Is the server overloaded? Running 2345ms or 46 ticks behind\n\
            [22Dec2026 13:46:26.123] [Server thread/WARN] [minecraft/MinecraftServer]: Can't keep up! Is the server overloaded? Running 5000ms or 100 ticks behind\n\
            [14:00:00] [Server thread/INFO]: <Steve> Can't keep up!\n";
        let spikes: Vec<_> = spikes_in(log)
            .into_iter()
            .map(|spike| (spike.time, spike.behind_ms))
            .collect();
        assert_eq!(spikes, [("13:46:26".to_owned(), 5000), ("12:30:05".to_owned(), 2345)]);
    }

    #[test]
    fn slow_ticks_are_lag_before_the_tps_drops() {
        let reading = |tps, tick_ms| Reading {
            tps,
            tick_ms,
            ..Reading::default()
        };
        assert!(!is_lagging(&reading(20.0, Some(12.0))));
        assert!(!is_lagging(&reading(19.5, None)));
        assert!(is_lagging(&reading(20.0, Some(48.0))));
        assert!(is_lagging(&reading(15.0, None)));
    }
}
