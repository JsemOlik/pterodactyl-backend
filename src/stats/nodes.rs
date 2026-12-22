//! What the servers on each node used together. Wings doesn't report the rest of the machine.

use laravel::db;
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::Serialize;
use utoipa::ToSchema;

use super::{MINUTE, QUARTER_HOUR, ROWS_AT_ONCE, StatsRange, signed};
use crate::alerts::Report;
use crate::models::Node;

/// What the node's servers used over one step of time. Steps when Wings didn't answer are left out.
#[derive(Debug, Serialize, db::FromRow, ToSchema)]
pub struct NodeStatsPoint {
    /// The start of the step.
    #[schema(value_type = String, format = DateTime)]
    pub at: Timestamp,
    /// Average percent of one thread, so 200 is two full threads.
    pub cpu: f64,
    pub cpu_peak: f64,
    /// Average bytes.
    pub memory: i64,
    pub memory_peak: i64,
    /// Bytes on disk, including servers that are off.
    pub disk: i64,
    /// The most servers that ran at once.
    pub running: i32,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct NodeStatsHistory {
    #[schema(value_type = String, format = DateTime)]
    pub from: Timestamp,
    #[schema(value_type = String, format = DateTime)]
    pub to: Timestamp,
    /// How many seconds each point covers.
    pub step: i32,
    pub points: Vec<NodeStatsPoint>,
}

struct Sample {
    node_id: u64,
    at: Timestamp,
    cpu: f64,
    memory: i64,
    disk: i64,
    running: i32,
}

/// Saves the minute of every node that answered. One that's already saved is left alone.
pub(super) async fn record(reports: &[Report], at: Timestamp) -> laravel::Result<()> {
    let samples: Vec<Sample> = reports
        .iter()
        .filter_map(|(node, details)| {
            let servers = details.as_ref()?;
            let running = servers.values().filter(|server| server.state != "offline");
            Some(Sample {
                node_id: node.id,
                at,
                // Adding up nothing gives -0.
                cpu: running
                    .clone()
                    .map(|server| server.utilization.cpu_absolute)
                    .sum::<f64>()
                    + 0.0,
                memory: running
                    .clone()
                    .map(|server| signed(server.utilization.memory_bytes))
                    .sum(),
                disk: servers.values().map(|server| server.utilization.disk_bytes).sum(),
                running: i32::try_from(running.count()).unwrap_or(i32::MAX),
            })
        })
        .collect();

    for samples in samples.chunks(ROWS_AT_ONCE) {
        save(samples).await?;
    }

    Ok(())
}

async fn save(samples: &[Sample]) -> laravel::Result<()> {
    let quarter = f64::from(QUARTER_HOUR);
    db::query!(
        "WITH incoming (node_id, at, cpu, memory, disk, running) AS (\
             VALUES {...samples(node_id, at, cpu, memory, disk, running)}\
         ), fresh AS (\
             INSERT INTO node_stats (node_id, resolution, at, samples, cpu, cpu_peak, memory, memory_peak, disk, running) \
             SELECT node_id, {MINUTE}, at, 1, cpu, cpu, memory, memory, disk, running \
             FROM incoming ON CONFLICT DO NOTHING RETURNING *\
         ) \
         INSERT INTO node_stats AS total (node_id, resolution, at, samples, cpu, cpu_peak, memory, memory_peak, disk, \
             running) \
         SELECT node_id, {QUARTER_HOUR}, date_bin({quarter} * interval '1 second', at, TIMESTAMP '2000-01-01'), \
             samples, cpu, cpu_peak, memory, memory_peak, disk, running FROM fresh \
         ON CONFLICT (node_id, resolution, at) DO UPDATE SET \
             cpu = (total.cpu * total.samples + excluded.cpu) / (total.samples + 1), \
             cpu_peak = GREATEST(total.cpu_peak, excluded.cpu_peak), \
             memory = (total.memory * total.samples + excluded.memory) / (total.samples + 1), \
             memory_peak = GREATEST(total.memory_peak, excluded.memory_peak), \
             disk = excluded.disk, \
             running = GREATEST(total.running, excluded.running), \
             samples = total.samples + 1"
    )
    .statement()
    .await?;

    Ok(())
}

pub(super) async fn prune(minutes: Timestamp, quarters: Timestamp) -> laravel::Result<()> {
    db::query!(
        "DELETE FROM node_stats WHERE (resolution = {MINUTE} AND at < {minutes}) \
         OR (resolution = {QUARTER_HOUR} AND at < {quarters})"
    )
    .delete()
    .await?;

    Ok(())
}

/// What the node's servers used over the range, oldest first.
pub async fn history(node: &Node, range: StatsRange) -> laravel::Result<NodeStatsHistory> {
    let (resolution, step) = range.steps();
    let to = laravel::now().timestamp();
    let from = to - range.seconds().seconds();
    let width = f64::from(step);
    let points = db::query!(
        "SELECT date_bin({width} * interval '1 second', at, TIMESTAMP '2000-01-01') AS at, \
             SUM(cpu * samples) / SUM(samples) AS cpu, MAX(cpu_peak) AS cpu_peak, \
             (SUM(memory * samples) / SUM(samples))::bigint AS memory, MAX(memory_peak) AS memory_peak, \
             MAX(disk) AS disk, MAX(running) AS running \
         FROM node_stats WHERE node_id = {node.id} AND resolution = {resolution} AND at >= {from} \
         GROUP BY 1 ORDER BY 1"
    )
    .select_as::<NodeStatsPoint>()
    .await?;

    Ok(NodeStatsHistory { from, to, step, points })
}
