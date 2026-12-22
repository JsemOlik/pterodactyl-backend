//! Recognises why a Minecraft server crashed from what it wrote before it did, and says it in plain words.

use std::sync::LazyLock;

use regex::{Captures, Regex};
use serde::Serialize;
use utoipa::ToSchema;

/// How many mods an explanation names.
const MAX_MODS: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CrashKind {
    JavaTooOld,
    JavaTooNew,
    JavaOptions,
    JavaCrash,
    OutOfMemory,
    /// Something outside the game ended it, which is nearly always the memory limit.
    Killed,
    DiskFull,
    PortInUse,
    WrongAddress,
    Eula,
    MissingJar,
    MissingDependency,
    DuplicateMod,
    ClientMod,
    ModConflict,
    ModError,
    WorldTooNew,
    WorldInUse,
    BrokenEntity,
    TooSlow,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cause {
    pub kind: CrashKind,
    /// What happened.
    pub summary: String,
    /// What to do about it.
    pub advice: String,
    /// The line that gave it away.
    pub evidence: Option<String>,
}

type Explain = fn(&Captures<'_>, &str) -> (String, String);

struct Rule {
    kind: CrashKind,
    pattern: Regex,
    explain: Explain,
}

/// From most to least telling, since one problem often causes the messages of another.
static RULES: LazyLock<Vec<Rule>> = LazyLock::new(|| {
    let rule = |kind, pattern: &str, explain: Explain| Rule {
        kind,
        pattern: Regex::new(pattern).expect("a valid pattern"),
        explain,
    };
    vec![
        rule(CrashKind::Eula, r"(?i)you need to agree to the EULA", |_, _| {
            (
                "Minecraft's EULA hasn't been accepted.".to_owned(),
                "Start the server and accept it when the panel asks, or set eula=true in eula.txt.".to_owned(),
            )
        }),
        rule(
            CrashKind::JavaTooOld,
            r"class file version (\d+)\.\d+\)?, this version of the Java Runtime only recognizes class file versions up to (\d+)",
            |found, _| {
                let needed = java_of(&found[1]);
                java_too_old(&needed, Some(&java_of(&found[2])))
            },
        ),
        rule(
            CrashKind::JavaTooOld,
            r"requires running the server with Java (\d+)|requires version (\d+) or later of [^\n]*\(java\)",
            |found, _| java_too_old(first(found), None),
        ),
        rule(
            CrashKind::JavaTooNew,
            r"Unsupported Java detected \((\d+)[^)]*\)\. Only up to Java (\d+)",
            |found, _| {
                (
                    format!(
                        "The server runs on Java {}, which is too new for it.",
                        java_of(&found[1])
                    ),
                    format!("Pick a Docker image with Java {} on the Startup page.", &found[2]),
                )
            },
        ),
        rule(
            CrashKind::JavaTooNew,
            r"Unsupported class file major version (\d+)",
            |found, _| {
                (
                    format!(
                        "Something on the server can't handle Java {}, which is too new for it.",
                        java_of(&found[1])
                    ),
                    "Pick a Docker image with an older Java on the Startup page, or update the mod loader and mods."
                        .to_owned(),
                )
            },
        ),
        rule(
            CrashKind::JavaOptions,
            r"Unrecognized (?:VM )?option:? '?([^\s']+)|Invalid (?:maximum|initial) heap size: ?(\S+)|(Initial heap size set to a larger value than the maximum heap size)",
            |found, _| {
                (
                    format!("Java doesn't accept a setting in the start command: {}.", first(found)),
                    "Fix or remove it on the Startup page.".to_owned(),
                )
            },
        ),
        rule(
            CrashKind::MissingJar,
            r"Unable to access jarfile (\S+)|Invalid or corrupt jarfile (\S+)|Could not find or load main class (\S+)",
            |found, _| {
                (
                    format!("Java couldn't open {}, the file that starts the server.", first(found)),
                    "Check that the file is there and that the Startup page names the right one. Reinstalling the \
                     server on the Settings page downloads it again."
                        .to_owned(),
                )
            },
        ),
        rule(
            CrashKind::OutOfMemory,
            r"OutOfMemoryError: unable to create (?:new )?native thread",
            |_, _| {
                (
                    "The server couldn't start any more threads.".to_owned(),
                    "A plugin or mod may be starting too many, or the node limits how many a server can have. Ask an \
                 administrator to look at the node's limit."
                        .to_owned(),
                )
            },
        ),
        rule(
            CrashKind::OutOfMemory,
            r"java\.lang\.OutOfMemoryError[^\n]*|insufficient memory for the Java Runtime Environment",
            |_, _| {
                (
                    "The server ran out of memory.".to_owned(),
                    "Give it more memory, or lower the view distance and remove plugins or mods it doesn't need."
                        .to_owned(),
                )
            },
        ),
        rule(
            CrashKind::DiskFull,
            r"No space left on device|Disk quota exceeded",
            |_, _| {
                (
                "There was no disk space left.".to_owned(),
                "Delete what the server doesn't need, like old logs and backups made by plugins, or ask for more space."
                    .to_owned(),
            )
            },
        ),
        rule(CrashKind::WrongAddress, r"Cannot assign requested address", |_, _| {
            (
                "The server tried to use an address that isn't its own.".to_owned(),
                "Empty the server-ip line in server.properties, then start it again.".to_owned(),
            )
        }),
        rule(
            CrashKind::PortInUse,
            r"FAILED TO BIND TO PORT|Address already in use|Perhaps a server is already running on that port",
            |_, _| {
                (
                    "The port the server wants is already in use.".to_owned(),
                    "Check that server-port in server.properties is the server's main port from the Network page, \
                     and that no plugin or mod uses the same one."
                        .to_owned(),
                )
            },
        ),
        rule(
            CrashKind::MissingDependency,
            r"Mod ID: '[^']+', Requested by: '[^']+', Expected range: '[^']*'|Mod '[^']+' \([^)]+\) \S+ requires [^\n]+|Mod \S+ requires \S+ [^\n]+\n[^\n]*Currently, ",
            |_, text| {
                let needs = missing_dependencies(text);
                (
                    if needs.is_empty() {
                        "A mod needs another one that's missing, or a different version of it.".to_owned()
                    } else {
                        format!("Some mods are missing what they need: {}.", needs.join("; "))
                    },
                    "Install what's missing from the Plugins & mods page, or remove the mod that needs it.".to_owned(),
                )
            },
        ),
        rule(
            CrashKind::DuplicateMod,
            r"(?i)found (?:a )?duplicate mods?\b[^\n]*|duplicate mods found",
            |_, _| {
                (
                    "The same mod is installed more than once.".to_owned(),
                    "Open the mods folder and delete the older copy.".to_owned(),
                )
            },
        ),
        rule(
            CrashKind::ClientMod,
            r"Attempted to load class (\S+) for invalid dist DEDICATED_SERVER|Cannot load class (\S+) in environment type SERVER",
            |_, text| {
                (
                    match suspect(text) {
                        Some(name) => format!("{name} only works in the game itself, not on a server."),
                        None => "One of the mods only works in the game itself, not on a server.".to_owned(),
                    },
                    "Remove it from the mods folder. Minimaps, shaders and menu mods are the usual ones.".to_owned(),
                )
            },
        ),
        rule(
            CrashKind::ModConflict,
            r"Mixin apply (?:for mod (\S+) )?failed (\S+?)\.mixins?\.json|Mixin apply (?:for mod (\S+) )?failed",
            |found, _| {
                let name = found
                    .get(1)
                    .or_else(|| found.get(3))
                    .or_else(|| found.get(2))
                    .map(|name| name.as_str().trim_start_matches("mixins."));
                (
                    match name {
                        Some(name) => format!("The mod {name} doesn't fit this version of the game or another mod."),
                        None => "Two mods don't work together, or one is for another version of the game.".to_owned(),
                    },
                    "Update it, or remove it and try again.".to_owned(),
                )
            },
        ),
        rule(
            CrashKind::WorldTooNew,
            r"(?i)chunk saved with newer version of minecraft|world was saved (?:with|by) a newer version",
            |_, _| {
                (
                    "The world was last used by a newer version of Minecraft than the server runs.".to_owned(),
                    "Go back to the newer version, or restore a backup of the world from before the update. A world \
                     can't be turned back to an older version."
                        .to_owned(),
                )
            },
        ),
        rule(
            CrashKind::WorldInUse,
            r"session\.lock: already locked|DirectoryLock\$LockException|Failed to check session lock",
            |_, _| {
                (
                    "Something else is already using the world.".to_owned(),
                    "The server may still have been shutting down. Kill it, wait a moment and start it again."
                        .to_owned(),
                )
            },
        ),
        rule(
            CrashKind::BrokenEntity,
            r"Description: Ticking (block )?entity",
            |found, text| broken_entity(found.get(1).is_some(), text),
        ),
        rule(
            CrashKind::TooSlow,
            r"A single server tick took [\d.]+ seconds|Description: Watching Server|The server has stopped responding!",
            |_, _| {
                (
                    "The server froze for so long that it stopped itself.".to_owned(),
                    "It was doing more than it could keep up with, like generating new land, or a plugin or mod got \
                     stuck. Lower the view distance, and look in the crash report for the one that was busy."
                        .to_owned(),
                )
            },
        ),
        rule(
            CrashKind::JavaCrash,
            r"A fatal error has been detected by the Java Runtime Environment",
            |_, _| {
                (
                    "Java itself crashed.".to_owned(),
                    "Try another Docker image on the Startup page. If it keeps happening, the node's memory or a mod \
                     with its own native code may be at fault."
                        .to_owned(),
                )
            },
        ),
    ]
});

static STYLES: LazyLock<Regex> = LazyLock::new(|| pattern(r"\x1b\[[0-9;]*[A-Za-z]|§.|\r"));
static FORGE_NEEDS: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r"Mod ID: '([^']+)', Requested by: '([^']+)', Expected range: '([^']*)', Actual version: '([^']*)'")
});
static FABRIC_NEEDS: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r"Mod '([^']+)' \([^)]+\) \S+ requires ([^\n]+?), (which is missing|but only the wrong version)")
});
static NEOFORGE_NEEDS: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"Mod (\S+) requires (\S+) ([^\n]+)\n[^\n]*Currently, \S+ is ([^\n]+)"));
static SUSPECTS: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"Suspected Mods?(?:\(s\))?:[ \t]*([^\n,(]+)|Failure message: ([^\n(]+?) \([^)]*\) (?:has failed|encountered)",
    )
});
static ENTITY: LazyLock<Regex> = LazyLock::new(|| pattern(r"Entity Type: ([\w.:/-]+)"));
static ENTITY_PLACE: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"Entity's Exact location: (-?\d+)[.\d]*, (-?\d+)[.\d]*, (-?\d+)"));
static BLOCK: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?m)^\s*Name: ([\w.:/-]+) // "));
static BLOCK_PLACE: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"Block location: World: \((-?\d+), ?(-?\d+), ?(-?\d+)\)"));
static REPORT_ERROR: LazyLock<Regex> = LazyLock::new(|| pattern(r"Description: [^\n]*\n\s*([^\n]+)"));
static LOG_ERROR: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?m)^(?:Caused by: )?((?:[a-z_]\w*\.)+[A-Z][\w$]*(?:Exception|Error)\b[^\n]*)"));
static STOPPING: LazyLock<Regex> = LazyLock::new(|| pattern(r"Stopping (?:the )?server"));
/// What Minecraft writes when it stops because something went wrong, which also ends with stopping the server.
static CRASHED: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"crash report has been saved|Encountered an unexpected exception|Failed to start the minecraft server|FAILED TO BIND|Exception in server tick loop|has stopped responding!",
    )
});

fn pattern(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a valid pattern")
}

fn first<'a>(found: &'a Captures<'_>) -> &'a str {
    found.iter().skip(1).flatten().next().map_or("", |part| part.as_str())
}

/// Java 8 writes class files of version 52, and each one after it one more.
fn java_of(class_version: &str) -> String {
    class_version
        .parse::<u32>()
        .ok()
        .and_then(|version| version.checked_sub(44))
        .map_or_else(|| "?".to_owned(), |java| java.to_string())
}

fn java_too_old(needed: &str, current: Option<&str>) -> (String, String) {
    (
        match current {
            Some(current) => {
                format!("The server, or one of its mods, needs Java {needed}, but it runs on Java {current}.")
            }
            None => format!("The server, or one of its mods, needs Java {needed} or newer."),
        },
        format!("Pick a Docker image with Java {needed} on the Startup page."),
    )
}

fn missing_dependencies(text: &str) -> Vec<String> {
    let forge = FORGE_NEEDS.captures_iter(text).map(|found| {
        if found[4].contains("MISSING") {
            format!("{} needs {}", &found[2], &found[1])
        } else {
            format!(
                "{} needs another version of {} than {}",
                &found[2], &found[1], &found[4]
            )
        }
    });
    let fabric = FABRIC_NEEDS
        .captures_iter(text)
        .map(|found| format!("{} needs {}", &found[1], &found[2]));
    let neoforge = NEOFORGE_NEEDS
        .captures_iter(text)
        .map(|found| format!("{} needs {} {}", &found[1], &found[2], found[3].trim()));

    let mut needs: Vec<String> = Vec::new();
    for need in forge.chain(fabric).chain(neoforge) {
        if !needs.contains(&need) {
            needs.push(need);
        }
    }
    let more = needs.len().saturating_sub(MAX_MODS);
    needs.truncate(MAX_MODS);
    if more > 0 {
        needs.push(format!("and {more} more"));
    }

    needs
}

/// The mod the loader blames, when it names one.
fn suspect(text: &str) -> Option<String> {
    let found = SUSPECTS.captures(text)?;
    let name = first(&found).trim();

    (!name.is_empty() && !["none", "unknown"].contains(&name.to_lowercase().as_str())).then(|| name.to_owned())
}

fn broken_entity(block: bool, text: &str) -> (String, String) {
    let (names, places, what) = if block {
        (&BLOCK, &BLOCK_PLACE, "block")
    } else {
        (&ENTITY, &ENTITY_PLACE, "creature or item")
    };
    let name = names
        .captures(text)
        .map_or_else(|| format!("A {what}"), |found| format!("A {what} ({})", &found[1]));
    let place = places
        .captures(text)
        .map(|found| format!(" at {}, {}, {}", &found[1], &found[2], &found[3]))
        .unwrap_or_default();

    (
        format!("{name}{place} broke the game, and will again whenever that place is loaded."),
        "Restore a backup from before it happened, or remove it with a world editor. If it's from a mod, update the mod."
            .to_owned(),
    )
}

/// Text without colour codes, which would get between the words.
pub fn clean(text: &str) -> String {
    STYLES.replace_all(text, "").into_owned()
}

/// The first cause that's recognised in [cleaned](clean) text.
pub fn recognise(text: &str) -> Option<Cause> {
    let cause = RULES.iter().find_map(|rule| {
        let found = rule.pattern.captures(text)?;
        let (summary, advice) = (rule.explain)(&found, text);
        Some(Cause {
            kind: rule.kind,
            summary,
            advice,
            // A crash report's description only names the kind of crash, and the error below it says more.
            evidence: if found[0].starts_with("Description:") {
                error(text)
            } else {
                line_around(text, found.get(0)?.start())
            },
        })
    });

    cause.or_else(|| {
        let name = suspect(text)?;
        Some(Cause {
            kind: CrashKind::ModError,
            summary: format!("The mod {name} probably caused it."),
            advice: "Update it, or remove it and try again.".to_owned(),
            evidence: error(text),
        })
    })
}

/// For a crash nothing here recognises.
pub fn unknown(text: &str) -> Cause {
    Cause {
        kind: CrashKind::Unknown,
        summary: "The server crashed, but the panel doesn't recognise why.".to_owned(),
        advice: "If you changed a plugin, mod or setting just before, undo that first.".to_owned(),
        evidence: error(text),
    }
}

/// For a server that was running and then wasn't, without a word about it.
pub fn killed() -> Cause {
    Cause {
        kind: CrashKind::Killed,
        summary: "The server was cut off without writing why, which usually means it went over its memory limit."
            .to_owned(),
        advice: "Give it more memory, or let Java use less of it on the Startup page.".to_owned(),
        evidence: None,
    }
}

/// Whether a log ends with the server being stopped as it should.
pub fn stopped_normally(log: &str) -> bool {
    STOPPING.is_match(log) && !CRASHED.is_match(log)
}

pub fn says_it_crashed(log: &str) -> bool {
    CRASHED.is_match(log)
}

/// The exception in a crash report, or the last one in a log.
fn error(text: &str) -> Option<String> {
    let line = match REPORT_ERROR.captures(text) {
        Some(found) => found.get(1)?.as_str(),
        None => LOG_ERROR.captures_iter(text).last()?.get(1)?.as_str(),
    };

    Some(shortened(line))
}

fn line_around(text: &str, at: usize) -> Option<String> {
    let start = text[..at].rfind('\n').map_or(0, |newline| newline + 1);
    let line = text[start..].lines().next()?;

    Some(shortened(line))
}

fn shortened(line: &str) -> String {
    let line = line.trim();
    let mut short: String = line.chars().take(300).collect();
    if short.len() < line.len() {
        short.push('…');
    }

    short
}

#[cfg(test)]
mod tests {
    use super::{CrashKind, clean, recognise, stopped_normally, unknown};

    fn found(text: &str) -> (CrashKind, String) {
        let cause = recognise(&clean(text)).unwrap_or_else(|| panic!("nothing was recognised in {text}"));
        (cause.kind, cause.summary)
    }

    #[test]
    fn common_causes_are_recognised() {
        let cases = [
            (
                "Exception in thread \"main\" java.lang.UnsupportedClassVersionError: net/minecraft/bundler/Main has \
                 been compiled by a more recent version of the Java Runtime (class file version 65.0), this version of \
                 the Java Runtime only recognizes class file versions up to 61.0",
                CrashKind::JavaTooOld,
                "needs Java 21, but it runs on Java 17",
            ),
            (
                "[main/ERROR]: Minecraft 1.20.5 requires running the server with Java 21 or above.",
                CrashKind::JavaTooOld,
                "needs Java 21 or newer",
            ),
            (
                "\t - Replace 'OpenJDK 64-Bit Server VM' (java) 17\n\t - Mod 'Lithium' (lithium) 0.12 requires version \
                 21 or later of 'OpenJDK 64-Bit Server VM' (java), but only the wrong version is present: 17!",
                CrashKind::JavaTooOld,
                "needs Java 21 or newer",
            ),
            (
                "Unsupported Java detected (61.0). Only up to Java 16 is supported.",
                CrashKind::JavaTooNew,
                "runs on Java 17",
            ),
            (
                "Unrecognized VM option 'UseConcMarkSweepGC'\nError: Could not create the Java Virtual Machine.",
                CrashKind::JavaOptions,
                "UseConcMarkSweepGC",
            ),
            (
                "Error: Unable to access jarfile server.jar",
                CrashKind::MissingJar,
                "couldn't open server.jar",
            ),
            (
                "[Server thread/ERROR]: Encountered an unexpected exception\njava.lang.OutOfMemoryError: Java heap space",
                CrashKind::OutOfMemory,
                "ran out of memory",
            ),
            (
                "java.lang.OutOfMemoryError: unable to create native thread: possibly out of memory",
                CrashKind::OutOfMemory,
                "any more threads",
            ),
            (
                "\u{1b}[33m[Server thread/WARN]: **** FAILED TO BIND TO PORT!\u{1b}[0m\nThe exception was: \
                 java.net.BindException: Address already in use",
                CrashKind::PortInUse,
                "already in use",
            ),
            (
                "**** FAILED TO BIND TO PORT!\njava.net.BindException: Cannot assign requested address",
                CrashKind::WrongAddress,
                "isn't its own",
            ),
            (
                "Missing or unsupported mandatory dependencies:\n\tMod ID: 'flywheel', Requested by: 'create', \
                 Expected range: '[0.6,0.7)', Actual version: '[MISSING]'\n\tMod ID: 'forge', Requested by: 'jei', \
                 Expected range: '[47,)', Actual version: '43.2.0'",
                CrashKind::MissingDependency,
                "create needs flywheel; jei needs another version of forge than 43.2.0",
            ),
            (
                "Incompatible mods found!\n\t - Mod 'Sodium Extra' (sodium-extra) 0.5 requires any version of sodium, \
                 which is missing!",
                CrashKind::MissingDependency,
                "Sodium Extra needs any version of sodium",
            ),
            (
                "Mod §ecreate§r requires §6flywheel§r §o1.0 or above§r\n§7Currently, §6flywheel§r§7 is §onot installed§r",
                CrashKind::MissingDependency,
                "create needs flywheel 1.0 or above",
            ),
            (
                "java.lang.RuntimeException: Attempted to load class net/minecraft/client/gui/screens/Screen for \
                 invalid dist DEDICATED_SERVER",
                CrashKind::ClientMod,
                "not on a server",
            ),
            (
                "org.spongepowered.asm.mixin.transformer.throwables.MixinTransformerError\nCaused by: Mixin apply for \
                 mod examplemod failed examplemod.mixins.json:WorldMixin",
                CrashKind::ModConflict,
                "The mod examplemod",
            ),
            (
                "Failed to load: java.lang.UnsupportedOperationException: Server attempted to load chunk saved with \
                 newer version of minecraft! 3955 > 3465",
                CrashKind::WorldTooNew,
                "newer version",
            ),
            (
                "net.minecraft.util.DirectoryLock$LockException: /home/container/./world/session.lock: already locked \
                 (possibly by other Minecraft instance?)",
                CrashKind::WorldInUse,
                "already using the world",
            ),
            (
                "---- Minecraft Crash Report ----\nDescription: Ticking entity\n\njava.lang.NullPointerException: x\n\
                 -- Entity being ticked --\nDetails:\n\tEntity Type: minecraft:zombie (net.minecraft.Zombie)\n\t\
                 Entity's Exact location: 104.50, 64.00, -33.21",
                CrashKind::BrokenEntity,
                "(minecraft:zombie) at 104, 64, -33",
            ),
            (
                "Description: Ticking block entity\n\nx\n-- Block entity being ticked --\nDetails:\n\tName: \
                 minecraft:hopper // net.minecraft.Hopper\n\tBlock location: World: (10,64,-20), Section: (at 1,2,3)",
                CrashKind::BrokenEntity,
                "A block (minecraft:hopper) at 10, 64, -20",
            ),
            (
                "Description: Watching Server\n\njava.lang.Error: ServerHangWatchdog detected that a single server \
                 tick took 60.00 seconds (should be max 0.05)",
                CrashKind::TooSlow,
                "froze",
            ),
            (
                "Description: Unexpected error\n\nFailure message: Example Mod (examplemod) has failed to load correctly",
                CrashKind::ModError,
                "The mod Example Mod",
            ),
        ];
        for (text, kind, says) in cases {
            let (recognised, summary) = found(text);
            assert_eq!(recognised, kind, "{text}");
            assert!(summary.contains(says), "{summary}");
        }
    }

    #[test]
    fn other_crashes_show_the_error() {
        let report =
            "Description: Exception in server tick loop\n\njava.lang.IllegalStateException: Oh no\n\tat x.y(Z)";
        assert_eq!(recognise(report), None);
        assert_eq!(
            unknown(report).evidence.as_deref(),
            Some("java.lang.IllegalStateException: Oh no")
        );
    }

    #[test]
    fn stopping_on_purpose_is_told_from_crashing() {
        assert!(stopped_normally("[Server thread/INFO]: Stopping server\nSaving worlds"));
        assert!(!stopped_normally(
            "Encountered an unexpected exception\nThis crash report has been saved to: x\nStopping server"
        ));
        assert!(!stopped_normally("[Server thread/INFO]: Steve joined the game"));
    }
}
