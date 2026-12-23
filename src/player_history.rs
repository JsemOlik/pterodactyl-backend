//! Who played on a Minecraft server and when. The stats recorder pings every server each minute anyway, and this keeps
//! the names it gets back as visits.

use laravel::db;
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::minecraft::Status;
use crate::models::Server;

/// How many minutes someone can be missing and still be on the same visit.
const GAP: i64 = 3;
/// The same when the server named only some of its players, since it picks others each time.
const GAP_WHEN_INCOMPLETE: i64 = 15;

/// Someone who was seen counts as having played that whole minute.
const MINUTE: i64 = 60;

/// A plugin can name any number of players.
const NAMES_PER_SERVER: usize = 200;
const ROWS_AT_ONCE: usize = 1000;

const KEPT_DAYS: i64 = 365;

/// How many players, and visits of theirs, a history has at most.
const MAX_PLAYERS: i64 = 200;
const MAX_VISITS: i64 = 3000;

/// How far back to look.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Enum, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PlayerHistoryRange {
    Day,
    #[default]
    Week,
    Month,
    Year,
}

impl PlayerHistoryRange {
    fn days(self) -> i64 {
        match self {
            Self::Day => 1,
            Self::Week => 7,
            Self::Month => 30,
            Self::Year => KEPT_DAYS,
        }
    }
}

/// From when to when someone played, to the minute.
#[derive(Debug, Serialize, ToSchema)]
pub struct PlayerVisit {
    #[schema(value_type = String, format = DateTime)]
    pub from: Timestamp,
    #[schema(value_type = String, format = DateTime)]
    pub to: Timestamp,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct PlayerRecord {
    pub name: String,
    pub online: bool,
    /// How long they played in the range.
    pub seconds: i64,
    /// How often they came in the range.
    pub visits_count: i64,
    /// The first time the panel saw them, in the range or before it.
    #[schema(value_type = String, format = DateTime)]
    pub first_seen: Timestamp,
    #[schema(value_type = String, format = DateTime)]
    pub last_seen: Timestamp,
    /// Newest first. With very many visits in the range, the oldest are left out.
    pub visits: Vec<PlayerVisit>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct PlayerHistory {
    #[schema(value_type = String, format = DateTime)]
    pub from: Timestamp,
    #[schema(value_type = String, format = DateTime)]
    pub to: Timestamp,
    /// How many people played in the range. `players` has the 200 who did last.
    pub total: i64,
    pub players: Vec<PlayerRecord>,
}

struct Seen {
    server_id: u64,
    name: String,
    since: Timestamp,
}

/// Saves who was on each server at `at`: their visit goes on, or a new one starts.
pub async fn record(servers: &[(u64, Status)], at: Timestamp) -> laravel::Result<()> {
    let seen: Vec<Seen> = servers
        .iter()
        .flat_map(|(server_id, status)| {
            let complete = status.names.len() >= status.count.online as usize;
            let gap = if complete { GAP } else { GAP_WHEN_INCOMPLETE };
            status.names.iter().take(NAMES_PER_SERVER).map(move |name| Seen {
                server_id: *server_id,
                name: name.clone(),
                since: at - gap.minutes(),
            })
        })
        .collect();

    for seen in seen.chunks(ROWS_AT_ONCE) {
        db::query!(
            "WITH seen (server_id, name, since) AS (VALUES {...seen(server_id, name, since)}), \
             latest AS (\
                 SELECT DISTINCT ON (server_id, name) id, server_id, name, seen_at FROM player_sessions \
                 WHERE (server_id, name) IN (SELECT server_id, name FROM seen) \
                 ORDER BY server_id, name, seen_at DESC\
             ), going_on AS (\
                 UPDATE player_sessions AS visit SET seen_at = GREATEST(visit.seen_at, {at}) \
                 FROM latest JOIN seen USING (server_id, name) \
                 WHERE visit.id = latest.id AND latest.seen_at >= seen.since \
                 RETURNING visit.server_id, visit.name\
             ) \
             INSERT INTO player_sessions (server_id, name, joined_at, seen_at) \
             SELECT server_id, name, {at}, {at} FROM seen \
             WHERE (server_id, name) NOT IN (SELECT server_id, name FROM going_on)"
        )
        .statement()
        .await?;
    }

    Ok(())
}

/// Forgets visits after a year.
pub async fn prune() -> laravel::Result<()> {
    let oldest = laravel::now().timestamp() - (KEPT_DAYS * 24).hours();
    db::query!("DELETE FROM player_sessions WHERE seen_at < {oldest}")
        .delete()
        .await?;

    Ok(())
}

/// Who played on the server over the range, the last to play first.
pub async fn history(server: &Server, range: PlayerHistoryRange) -> laravel::Result<PlayerHistory> {
    #[derive(db::FromRow)]
    struct Player {
        name: String,
        seconds: i64,
        visits_count: i64,
        first_seen: Timestamp,
        last_seen: Timestamp,
        total: i64,
    }
    #[derive(db::FromRow)]
    struct Visit {
        name: String,
        joined_at: Timestamp,
        seen_at: Timestamp,
    }

    let to = laravel::now().timestamp();
    let from = to - (range.days() * 24).hours();
    let online_since = to - GAP.minutes();
    let players = db::query!(
        "SELECT name, \
             (SUM(EXTRACT(EPOCH FROM seen_at - GREATEST(joined_at, {from})) + {MINUTE}) \
                 FILTER (WHERE seen_at >= {from}))::bigint AS seconds, \
             COUNT(*) FILTER (WHERE seen_at >= {from}) AS visits_count, \
             MIN(joined_at) AS first_seen, MAX(seen_at) AS last_seen, COUNT(*) OVER () AS total \
         FROM player_sessions WHERE server_id = {server.id} \
         GROUP BY name HAVING MAX(seen_at) >= {from} ORDER BY last_seen DESC, name LIMIT {MAX_PLAYERS}"
    )
    .select_as::<Player>()
    .await?;
    let visits = db::query!(
        "SELECT name, joined_at, seen_at FROM player_sessions WHERE server_id = {server.id} AND seen_at >= {from} \
         ORDER BY joined_at DESC LIMIT {MAX_VISITS}"
    )
    .select_as::<Visit>()
    .await?;

    Ok(PlayerHistory {
        from,
        to,
        total: players.first().map_or(0, |player| player.total),
        players: players
            .into_iter()
            .map(|player| PlayerRecord {
                visits: visits
                    .iter()
                    .filter(|visit| visit.name == player.name)
                    .map(|visit| PlayerVisit {
                        from: visit.joined_at,
                        to: visit.seen_at + MINUTE.seconds(),
                    })
                    .collect(),
                online: player.last_seen >= online_since,
                name: player.name,
                seconds: player.seconds,
                visits_count: player.visits_count,
                first_seen: player.first_seen,
                last_seen: player.last_seen,
            })
            .collect(),
    })
}
