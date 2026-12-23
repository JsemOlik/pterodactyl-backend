//! Measures a Minecraft server's TPS: how many times a second the game moves forward, 20 when it keeps up. The game
//! only tells its own console, so the panel types the command its software has for that and reads the answer.

use std::sync::LazyLock;
use std::time::Duration;

use laravel::cache;
use laravel::http::client;
use laravel::time::ToSpan;
use regex::Regex;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::addons::{AddonLoader, detect};
use crate::crashes::clean;
use crate::http::handlers::servers::with_variables;
use crate::models::{Node, Server};
use crate::wings;

/// What the game aims for.
pub const FULL: f64 = 20.0;

/// The answer is on the console right away, unless the server lags badly.
const LOOKS: usize = 8;
const BETWEEN_LOOKS: Duration = Duration::from_millis(400);

#[derive(Clone, Debug, Default, PartialEq, Serialize, ToSchema)]
pub struct Reading {
    /// Over the last minute on Paper and Spigot, and the last few seconds on others.
    pub tps: f64,
    /// Over the last five minutes, which only Paper and Spigot know.
    pub tps_5m: Option<f64>,
    /// How many milliseconds the game works on each tick. Over 50, it falls behind. Paper and Spigot don't say.
    pub tick_ms: Option<f64>,
    /// How long each world takes, on Forge and NeoForge.
    pub worlds: Vec<WorldTime>,
}

#[derive(Clone, Debug, PartialEq, Serialize, ToSchema)]
pub struct WorldTime {
    pub name: String,
    pub tick_ms: f64,
}

#[derive(Debug)]
pub enum Failure {
    /// This software, or version of the game, has no command for it.
    Unsupported,
    /// Nothing came back in time.
    NoAnswer,
    Wings(client::Error),
    Other(laravel::Error),
}

impl From<client::Error> for Failure {
    fn from(error: client::Error) -> Self {
        Self::Wings(error)
    }
}

/// Which command to use. Finding out takes a few requests to Wings, so it's remembered.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Command {
    Paper,
    Forge,
    Neoforge,
    Vanilla,
    None,
}

impl Command {
    fn of(loader: Option<AddonLoader>, game_version: Option<&str>) -> Self {
        match loader {
            Some(AddonLoader::Paper | AddonLoader::Purpur | AddonLoader::Spigot) => Self::Paper,
            // The first NeoForge was still Forge by name.
            Some(AddonLoader::Neoforge) if game_version == Some("1.20.1") => Self::Forge,
            Some(AddonLoader::Neoforge) => Self::Neoforge,
            Some(AddonLoader::Forge) => Self::Forge,
            Some(AddonLoader::Fabric | AddonLoader::Quilt) | None => Self::Vanilla,
            // Folia has no single TPS, and proxies have none at all.
            Some(_) => Self::None,
        }
    }

    fn line(self) -> Option<&'static str> {
        match self {
            Self::Paper => Some("tps"),
            Self::Forge => Some("forge tps"),
            Self::Neoforge => Some("neoforge tps"),
            // Since Minecraft 1.20.3.
            Self::Vanilla => Some("tick query"),
            Self::None => None,
        }
    }
}

fn command_key(server: &Server) -> String {
    format!("tps_command:{}", server.uuid)
}

async fn command(node: &Node, server: &Server) -> Result<Command, Failure> {
    if let Ok(Some(command)) = cache::get::<Command>(&command_key(server)).await {
        return Ok(command);
    }
    let server = with_variables(server.id).await.map_err(Failure::Other)?;
    let detected = detect::detect(node, &server).await?;
    let command = Command::of(detected.loader, detected.game_version.as_deref());
    remember(&server, command).await;

    Ok(command)
}

async fn remember(server: &Server, command: Command) {
    if let Err(error) = cache::put(&command_key(server), &command, 1.hour()).await {
        tracing::debug!(server = server.id, ?error, "couldn't remember the server's TPS command");
    }
}

/// Types the command and waits for the answer. The server has to be running.
pub async fn measure(node: &Node, server: &Server) -> Result<Reading, Failure> {
    let command = command(node, server).await?;
    let line = command.line().ok_or(Failure::Unsupported)?;

    let before = wings::console(node, server).await?;
    wings::send_command(node, server, line).await?;
    for _ in 0..LOOKS {
        tokio::time::sleep(BETWEEN_LOOKS).await;
        let after = wings::console(node, server).await?;
        let answer = clean(&added(&before, &after).join("\n"));
        if let Some(reading) = read(&answer) {
            return Ok(reading);
        }
        if UNKNOWN.is_match(&answer) {
            // Don't fill the console with errors until someone may have updated the game.
            remember(server, Command::None).await;
            return Err(Failure::Unsupported);
        }
    }

    Err(Failure::NoAnswer)
}

/// The lines that came after `before`. Wings gives the last 100, so older ones drop off the start.
fn added<'a>(before: &[String], after: &'a [String]) -> &'a [String] {
    (0..=before.len())
        .map(|dropped| &before[dropped..])
        .find(|rest| after.starts_with(rest))
        .map_or(after, |rest| &after[rest.len()..])
}

static UNKNOWN: LazyLock<Regex> = LazyLock::new(|| pattern(r"Unknown (or incomplete )?command"));
/// `TPS from last 1m, 5m, 15m: *20.0, 19.8, 20.0`, where some also start with `5s`.
static PAPER: LazyLock<Regex> = LazyLock::new(|| pattern(r"TPS from last ([\w, ]+): ([*\d., ]+)"));
/// `Dim minecraft:overworld (…): Mean tick time: 1.234 ms. Mean TPS: 20.000`
static FORGE: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"(?m)(?:^|\]: )(?:Dim +)?([^\s(\[\]][^(\[\]\n]*?) *(?:\([^)\n]*\) *)?: Mean tick time: ([\d.,]+) ?ms\. Mean TPS: ([\d.,]+)",
    )
});
/// `Overall: 20.000 TPS (1.234 ms/tick)`
static NEOFORGE: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?m)(?:^|\]: )([^\s\[\]][^\[\]\n]*?): ([\d.,]+) TPS \(([\d.,]+) ms/tick\)"));
static VANILLA_TICK: LazyLock<Regex> = LazyLock::new(|| pattern(r"Average time per tick: ([\d.,]+) ?ms"));
static VANILLA_TARGET: LazyLock<Regex> = LazyLock::new(|| pattern(r"Target tick rate: ([\d.,]+) per second"));

fn pattern(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a valid pattern")
}

/// A number, written with a point or a comma depending on the machine's language.
fn number(text: &str) -> Option<f64> {
    text.trim().trim_start_matches('*').replace(',', ".").parse().ok()
}

fn read(answer: &str) -> Option<Reading> {
    if let Some(found) = PAPER.captures(answer) {
        let values: Vec<f64> = found[2].split(", ").filter_map(number).collect();
        let over = |name: &str| {
            let at = found[1].split(", ").position(|label| label.trim() == name)?;
            values.get(at).map(|tps| tps.min(FULL))
        };
        return Some(Reading {
            tps: over("1m")?,
            tps_5m: over("5m"),
            ..Reading::default()
        });
    }

    let mut worlds: Vec<(String, f64, f64)> = FORGE
        .captures_iter(answer)
        .filter_map(|found| Some((found[1].to_owned(), number(&found[3])?, number(&found[2])?)))
        .collect();
    if worlds.is_empty() {
        worlds = NEOFORGE
            .captures_iter(answer)
            .filter_map(|found| Some((found[1].to_owned(), number(&found[2])?, number(&found[3])?)))
            .collect();
    }
    // It comes last, so the worlds are all there too.
    if let Some((_, tps, tick_ms)) = worlds.iter().find(|(name, ..)| name == "Overall") {
        return Some(Reading {
            tps: tps.min(FULL),
            tps_5m: None,
            tick_ms: Some(*tick_ms),
            worlds: worlds
                .iter()
                .filter(|(name, ..)| name != "Overall")
                .map(|(name, _, tick_ms)| WorldTime {
                    name: name.clone(),
                    tick_ms: *tick_ms,
                })
                .collect(),
        });
    }

    let tick_ms = number(&VANILLA_TICK.captures(answer)?[1])?;
    let target = VANILLA_TARGET
        .captures(answer)
        .and_then(|found| number(&found[1]))
        .unwrap_or(FULL);
    Some(Reading {
        tps: if tick_ms > 0.0 {
            (1000.0 / tick_ms).min(target)
        } else {
            target
        },
        tick_ms: Some(tick_ms),
        ..Reading::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paper_and_spigot() {
        let reading = read("[12:00:00 INFO]: TPS from last 1m, 5m, 15m: 14.25, *20.0, 20.0").unwrap();
        assert_eq!((reading.tps, reading.tps_5m), (14.25, Some(20.0)));
        // Purpur and Pufferfish add the last five seconds.
        let reading = read("TPS from last 5s, 1m, 5m, 15m: 5.0, *20.02, 19.5, 20.0").unwrap();
        assert_eq!((reading.tps, reading.tps_5m), (20.0, Some(19.5)));
    }

    #[test]
    fn forge() {
        let reading = read(
            "[12:00:00] [Server thread/INFO] [minecraft/DedicatedServer]: Dim minecraft:the_nether (minecraft:the_nether): Mean tick time: 1.500 ms. Mean TPS: 20.000\n\
             [12:00:00] [Server thread/INFO] [minecraft/DedicatedServer]: Dim  0 (overworld) : Mean tick time: 60,000 ms. Mean TPS: 16,667\n\
             [12:00:00] [Server thread/INFO] [minecraft/DedicatedServer]: Overall: Mean tick time: 62.500 ms. Mean TPS: 16.000",
        )
        .unwrap();
        assert_eq!((reading.tps, reading.tick_ms), (16.0, Some(62.5)));
        let worlds: Vec<_> = reading
            .worlds
            .iter()
            .map(|world| (world.name.as_str(), world.tick_ms))
            .collect();
        assert_eq!(worlds, [("minecraft:the_nether", 1.5), ("0", 60.0)]);
    }

    #[test]
    fn neoforge() {
        let reading = read(
            "[22Dec2026 12:00:00.123] [Server thread/INFO] [minecraft/MinecraftServer]: Overworld: 20.000 TPS (8.500 ms/tick)\n\
             [22Dec2026 12:00:00.123] [Server thread/INFO] [minecraft/MinecraftServer]: Overall: 20.000 TPS (9.250 ms/tick)",
        )
        .unwrap();
        assert_eq!((reading.tps, reading.tick_ms), (20.0, Some(9.25)));
        assert_eq!(reading.worlds[0].name, "Overworld");
    }

    #[test]
    fn half_an_answer_isnt_read() {
        assert_eq!(
            read("[12:00:00] [Server thread/INFO]: Overworld: 20.000 TPS (8.500 ms/tick)"),
            None
        );
        assert_eq!(read("[12:00:00] [Server thread/INFO]: <Steve> what's the TPS"), None);
    }

    #[test]
    fn vanilla_and_fabric() {
        let answer = |ms: &str| {
            format!(
                "[12:00:00] [Server thread/INFO]: The game is running normally\n\
                 [12:00:00] [Server thread/INFO]: Target tick rate: 20.0 per second.\n\
                 Average time per tick: {ms}ms (Target: 50.0ms)"
            )
        };
        assert_eq!(read(&answer("3.2")).unwrap().tps, 20.0);
        assert_eq!(read(&answer("80.0")).unwrap().tps, 12.5);
    }

    #[test]
    fn only_new_lines_count() {
        let lines = |text: &str| text.split(' ').map(str::to_owned).collect::<Vec<_>>();
        assert_eq!(added(&lines("a b c"), &lines("a b c d e")), lines("d e"));
        assert_eq!(added(&lines("a b c"), &lines("b c d")), lines("d"));
        assert_eq!(added(&lines("a b"), &lines("a b")), Vec::<String>::new());
        assert_eq!(added(&lines("a b"), &lines("x y")), lines("x y"));
    }

    #[test]
    fn the_command_depends_on_the_software() {
        use AddonLoader::*;
        assert_eq!(Command::of(Some(Purpur), None).line(), Some("tps"));
        assert_eq!(Command::of(Some(Neoforge), Some("1.20.1")).line(), Some("forge tps"));
        assert_eq!(Command::of(Some(Neoforge), Some("1.21.1")).line(), Some("neoforge tps"));
        assert_eq!(Command::of(None, None).line(), Some("tick query"));
        assert_eq!(Command::of(Some(Folia), None).line(), None);
    }
}
