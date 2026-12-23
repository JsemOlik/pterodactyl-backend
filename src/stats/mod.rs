//! What each server used over the last month. Every minute the scheduler asks each node's Wings about its servers and
//! keeps the answers for two days, and adds them up into quarter-hour rows that are kept for 30. The same goes for each
//! node as a whole.

pub mod nodes;

use std::collections::HashMap;

use laravel::db;
use laravel::prelude::*;
use laravel::stream::{self, StreamExt};
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::alerts;
use crate::minecraft;
use crate::models::{Node, Server};
use crate::performance::tps;
use crate::player_history;
use crate::wings::{self, ServerDetails};
use crate::workloads::Capability;

const MINUTE: i32 = 60;
const QUARTER_HOUR: i32 = 15 * 60;

/// How often the TPS is measured, which leaves a line in the server's console.
const TPS_EVERY: i64 = 5 * 60;

/// How many nodes, and then game servers, are asked at once.
const NODES_AT_ONCE: usize = 10;
const PINGS_AT_ONCE: usize = 25;

/// PostgreSQL takes 65,535 parameters in a statement, and a row has 11.
const ROWS_AT_ONCE: usize = 1000;

/// How far back to look.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Enum, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum StatsRange {
    QuarterHour,
    Hour,
    HalfDay,
    #[default]
    Day,
    Week,
    Month,
}

impl StatsRange {
    fn seconds(self) -> i64 {
        match self {
            Self::QuarterHour => 15 * 60,
            Self::Hour => 60 * 60,
            Self::HalfDay => 12 * 60 * 60,
            Self::Day => 24 * 60 * 60,
            Self::Week => 7 * 24 * 60 * 60,
            Self::Month => 30 * 24 * 60 * 60,
        }
    }

    /// Which rows to read, and how many seconds each point on the graph covers: 15 to 360 points in all.
    fn steps(self) -> (i32, i32) {
        match self {
            Self::QuarterHour | Self::Hour => (MINUTE, 60),
            Self::HalfDay | Self::Day => (MINUTE, 5 * 60),
            Self::Week => (QUARTER_HOUR, 30 * 60),
            Self::Month => (QUARTER_HOUR, 2 * 60 * 60),
        }
    }
}

/// What the server used over one step of time. Steps it was offline for are left out.
#[derive(Debug, Serialize, db::FromRow, ToSchema)]
pub struct StatsPoint {
    /// The start of the step.
    #[schema(value_type = String, format = DateTime)]
    pub at: Timestamp,
    /// Average percent of one thread, so 200 is two full threads.
    pub cpu: f64,
    pub cpu_peak: f64,
    /// Average bytes.
    pub memory: i64,
    pub memory_peak: i64,
    /// Bytes on disk.
    pub disk: i64,
    /// Average bytes per second received.
    pub rx: f64,
    /// Average bytes per second sent.
    pub tx: f64,
    /// The most players online. Empty for games that don't report them.
    pub players: Option<i32>,
    /// The lowest TPS measured, 20 when the game keeps up. Empty when nothing was.
    pub tps: Option<f64>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct StatsHistory {
    #[schema(value_type = String, format = DateTime)]
    pub from: Timestamp,
    #[schema(value_type = String, format = DateTime)]
    pub to: Timestamp,
    /// How many seconds each point covers.
    pub step: i32,
    pub points: Vec<StatsPoint>,
}

/// A minute of one server.
struct Sample {
    server_id: u64,
    at: Timestamp,
    cpu: f64,
    memory: i64,
    disk: i64,
    rx: f64,
    tx: f64,
    rx_total: i64,
    tx_total: i64,
    players: Option<i32>,
    tps: Option<f64>,
}

#[derive(db::FromRow)]
struct Totals {
    server_id: u64,
    at: Timestamp,
    rx_total: i64,
    tx_total: i64,
}

/// Records what every running server is using. Called every minute by the scheduler.
pub async fn record() -> laravel::Result<()> {
    let nodes = Node::query().get().await?;
    let reports: Vec<alerts::Report> = stream::iter(nodes)
        .map(|node| async move {
            match wings::all_server_details(&node).await {
                Ok(servers) => (node, Some(servers)),
                Err(error) => {
                    tracing::debug!(node = node.id, %error, "couldn't get the node's server stats from Wings");
                    (node, None)
                }
            }
        })
        .buffer_unordered(NODES_AT_ONCE)
        .collect()
        .await;

    // The whole minute, so every server's points line up.
    let now = laravel::now().timestamp().as_second();
    let at = Timestamp::from_second(now - now.rem_euclid(i64::from(MINUTE)))?;

    // The graphs don't depend on the emails.
    if let Err(error) = alerts::watch(&reports, at).await {
        tracing::error!(?error, "couldn't check the servers and nodes for problems");
    }

    nodes::record(&reports, at).await?;

    let mut running = Vec::new();
    for (node, details) in reports {
        let Some(details) = details else { continue };
        let servers = Server::query()
            .filter(Server::node_id.eq(node.id))
            .with((Server::egg, Server::allocation))
            .get()
            .await?;
        running.extend(servers.into_iter().filter_map(|server| {
            let details = details.get(&server.uuid).filter(|details| details.state != "offline")?;
            Some((server, node.clone(), details.clone()))
        }));
    }
    if running.is_empty() {
        return Ok(());
    }

    let previous = previous_totals(at).await?;
    let answers: Vec<(Sample, Option<minecraft::Status>)> = stream::iter(running)
        .map(|(server, node, details)| {
            let previous = previous.get(&server.id);
            async move {
                let status = ping(&server, &node, &details).await;
                let players = status.as_ref().map(|status| status.count.online);
                let mut sample = sample(&server, at, &details, previous);
                sample.players = players.and_then(|online| i32::try_from(online).ok());
                // An empty server has nothing to lag with, and some versions of the game sleep then.
                if server.record_tps && players > Some(0) && at.as_second() % TPS_EVERY == 0 {
                    sample.tps = tps(&server, &node).await;
                }
                (sample, status)
            }
        })
        .buffer_unordered(PINGS_AT_ONCE)
        .collect()
        .await;

    let mut samples = Vec::with_capacity(answers.len());
    let mut online = Vec::new();
    for (sample, status) in answers {
        if let Some(status) = status {
            online.push((sample.server_id, status));
        }
        samples.push(sample);
    }

    for samples in samples.chunks(ROWS_AT_ONCE) {
        save(samples).await?;
    }

    player_history::record(&online, at).await
}

/// Asks a Minecraft server who's on it.
async fn ping(server: &Server, node: &Node, details: &ServerDetails) -> Option<minecraft::Status> {
    if details.state != "running" || !server.capabilities().contains(&Capability::Players) {
        return None;
    }
    let (host, port) = minecraft::address(node, &server.allocation)?;

    minecraft::status(&host, port).await.ok()
}

async fn tps(server: &Server, node: &Node) -> Option<f64> {
    match tps::measure(node, server).await {
        // The longer average has everything since the last time in it.
        Ok(reading) => Some(reading.tps_5m.unwrap_or(reading.tps)),
        Err(failure) => {
            tracing::debug!(server = server.id, ?failure, "couldn't measure the server's TPS");
            None
        }
    }
}

/// Each server's network totals the last time it was recorded, in the past few minutes.
async fn previous_totals(at: Timestamp) -> laravel::Result<HashMap<u64, Totals>> {
    let since = at - 5.minutes();
    let totals = db::query!(
        "SELECT DISTINCT ON (server_id) server_id, at, rx_total, tx_total FROM server_stats \
         WHERE resolution = {MINUTE} AND at >= {since} AND at < {at} ORDER BY server_id, at DESC"
    )
    .select_as::<Totals>()
    .await?;

    Ok(totals.into_iter().map(|totals| (totals.server_id, totals)).collect())
}

fn sample(server: &Server, at: Timestamp, details: &ServerDetails, previous: Option<&Totals>) -> Sample {
    let usage = &details.utilization;
    let (rx_total, tx_total) = (signed(usage.network.rx_bytes), signed(usage.network.tx_bytes));
    let rate = |total: i64, before: fn(&Totals) -> i64| {
        previous.map_or(0.0, |previous| {
            let seconds = at.as_second() - previous.at.as_second();
            let bytes = total - before(previous);
            // A total that went down means the server restarted, so there's no rate to work out.
            if bytes < 0 || seconds <= 0 {
                0.0
            } else {
                bytes as f64 / seconds as f64
            }
        })
    };

    Sample {
        server_id: server.id,
        at,
        cpu: usage.cpu_absolute,
        memory: signed(usage.memory_bytes),
        disk: usage.disk_bytes,
        rx: rate(rx_total, |totals| totals.rx_total),
        tx: rate(tx_total, |totals| totals.tx_total),
        rx_total,
        tx_total,
        players: None,
        tps: None,
    }
}

fn signed(bytes: u64) -> i64 {
    i64::try_from(bytes).unwrap_or(i64::MAX)
}

/// Saves the minutes, and adds the new ones to their quarter of an hour. A minute that's already saved is left alone,
/// so running twice counts nothing twice.
async fn save(samples: &[Sample]) -> laravel::Result<()> {
    let quarter = f64::from(QUARTER_HOUR);
    db::query!(
        "WITH incoming (server_id, at, cpu, memory, disk, rx, tx, rx_total, tx_total, players, tps) AS (\
             VALUES {...samples(server_id, at, cpu, memory, disk, rx, tx, rx_total, tx_total, players, tps)}\
         ), fresh AS (\
             INSERT INTO server_stats (server_id, resolution, at, samples, cpu, cpu_peak, memory, memory_peak, disk, \
                 rx, tx, rx_total, tx_total, players, tps) \
             SELECT server_id, {MINUTE}, at, 1, cpu, cpu, memory, memory, disk, rx, tx, rx_total, tx_total, players::int, \
                 tps::float8 \
             FROM incoming ON CONFLICT DO NOTHING RETURNING *\
         ) \
         INSERT INTO server_stats AS total (server_id, resolution, at, samples, cpu, cpu_peak, memory, memory_peak, \
             disk, rx, tx, rx_total, tx_total, players, tps) \
         SELECT server_id, {QUARTER_HOUR}, date_bin({quarter} * interval '1 second', at, TIMESTAMP '2000-01-01'), \
             samples, cpu, cpu_peak, memory, memory_peak, disk, rx, tx, rx_total, tx_total, players, tps FROM fresh \
         ON CONFLICT (server_id, resolution, at) DO UPDATE SET \
             cpu = (total.cpu * total.samples + excluded.cpu) / (total.samples + 1), \
             cpu_peak = GREATEST(total.cpu_peak, excluded.cpu_peak), \
             memory = (total.memory * total.samples + excluded.memory) / (total.samples + 1), \
             memory_peak = GREATEST(total.memory_peak, excluded.memory_peak), \
             disk = excluded.disk, \
             rx = (total.rx * total.samples + excluded.rx) / (total.samples + 1), \
             tx = (total.tx * total.samples + excluded.tx) / (total.samples + 1), \
             rx_total = excluded.rx_total, \
             tx_total = excluded.tx_total, \
             players = GREATEST(total.players, excluded.players), \
             tps = LEAST(total.tps, excluded.tps), \
             samples = total.samples + 1"
    )
    .statement()
    .await?;

    Ok(())
}

/// Deletes what's too old to show. Called every hour by the scheduler.
pub async fn prune() -> laravel::Result<()> {
    let now = laravel::now().timestamp();
    let (minutes, quarters) = (now - 48.hours(), now - (31 * 24).hours());
    db::query!(
        "DELETE FROM server_stats WHERE (resolution = {MINUTE} AND at < {minutes}) \
         OR (resolution = {QUARTER_HOUR} AND at < {quarters})"
    )
    .delete()
    .await?;

    nodes::prune(minutes, quarters).await?;
    player_history::prune().await
}

/// What the server used over the range, oldest first.
pub async fn history(server: &Server, range: StatsRange) -> laravel::Result<StatsHistory> {
    let (resolution, step) = range.steps();
    let to = laravel::now().timestamp();
    let from = to - range.seconds().seconds();
    let width = f64::from(step);
    let points = db::query!(
        "SELECT date_bin({width} * interval '1 second', at, TIMESTAMP '2000-01-01') AS at, \
             SUM(cpu * samples) / SUM(samples) AS cpu, MAX(cpu_peak) AS cpu_peak, \
             (SUM(memory * samples) / SUM(samples))::bigint AS memory, MAX(memory_peak) AS memory_peak, \
             MAX(disk) AS disk, SUM(rx * samples) / SUM(samples) AS rx, SUM(tx * samples) / SUM(samples) AS tx, \
             MAX(players) AS players, MIN(tps) AS tps \
         FROM server_stats WHERE server_id = {server.id} AND resolution = {resolution} AND at >= {from} \
         GROUP BY 1 ORDER BY 1"
    )
    .select_as::<StatsPoint>()
    .await?;

    Ok(StatsHistory { from, to, step, points })
}
