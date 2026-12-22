//! Why a Minecraft server crashed. Reads the crash report it left, or what it last wrote to its log, and looks for
//! problems the panel knows.

mod causes;

use laravel::db;
use laravel::http::client;
use laravel::time::Timestamp;
use serde::Serialize;
use utoipa::ToSchema;

use causes::Cause;
pub use causes::CrashKind;

use crate::models::{Node, Server};
use crate::wings::{
    self,
    files::{self, FileObject},
};

/// A crash report is well below this, even with hundreds of mods. A log can be larger, and then isn't read.
const MAX_FILE: u64 = 8 * 1024 * 1024;
/// How much of the end of a log is searched. What's further back didn't stop the server.
const LOG_TAIL: usize = 256 * 1024;
/// How long before the last line of the log a crash report can be written and still be about the same run.
const SAME_RUN: i64 = 10 * 60;

/// Times are noted by the minute.
const NOTICED_WITHIN: i64 = 60;

/// Why the server crashed, as far as the panel can tell.
#[derive(Clone, Debug, Serialize, ToSchema)]
#[schema(as = ServerCrash)]
pub struct Crash {
    pub kind: CrashKind,
    /// What happened, in a sentence.
    pub summary: String,
    /// What to do about it.
    pub advice: String,
    /// The line of the report or log that says so.
    pub evidence: Option<String>,
    /// The crash report or log to read more in.
    pub file: Option<String>,
    /// When that file was written.
    #[schema(value_type = Option<String>, format = DateTime)]
    pub at: Option<Timestamp>,
}

impl Crash {
    fn new(cause: Cause, file: Option<&Written>) -> Self {
        Self {
            kind: cause.kind,
            summary: cause.summary,
            advice: cause.advice,
            evidence: cause.evidence,
            file: file.map(|file| file.path.clone()),
            at: file.map(|file| file.at),
        }
    }
}

struct Written {
    path: String,
    at: Timestamp,
}

/// Explains the server's last crash, if there was one after `since`. `unasked` is whether the server is known to have
/// stopped by itself at that time, so a log that says nothing means it was killed.
pub async fn diagnose(
    node: &Node,
    server: &Server,
    running: bool,
    since: Timestamp,
    unasked: Option<Timestamp>,
) -> Result<Option<Crash>, client::Error> {
    let root = files::list(node, server, "/").await?;
    let report = newest_report(node, server, &root)
        .await?
        .filter(|report| report.at >= since);

    // While it runs, the log and the console are about this run and not the one that crashed.
    if !running {
        let log = if has_folder(&root, "logs") {
            newest(&files::list(node, server, "/logs").await?, "/logs", |name| {
                name == "latest.log"
            })
        } else {
            None
        };
        let of_last_run = report.as_ref().filter(|report| {
            log.as_ref()
                .is_none_or(|log| report.at.as_second() >= log.at.as_second() - SAME_RUN)
        });
        let written = match &log {
            Some(log) => read(node, server, &log.path).await?.unwrap_or_default(),
            None => String::new(),
        };
        if let Some(report) = of_last_run {
            return explain(node, server, report, &written).await.map(Some);
        }

        // Java writes here only when it can't even start the game. The container may be gone, and its output with it.
        let console = causes::clean(&wings::console(node, server).await.unwrap_or_default().join("\n"));
        if !causes::stopped_normally(&console) {
            if let Some(cause) = causes::recognise(&console) {
                return Ok(Some(Crash::new(cause, None)));
            }
            // A quiet server may not have written anything for hours before it was killed.
            let log = log.filter(|log| log.at >= since || unasked.is_some());
            if !causes::stopped_normally(&written)
                && let Some(log) = log
            {
                if let Some(cause) = causes::recognise(&written) {
                    return Ok(Some(Crash::new(cause, Some(&log))));
                }
                if causes::says_it_crashed(&written) {
                    return Ok(Some(Crash::new(causes::unknown(&written), Some(&log))));
                }
                if unasked.is_some_and(|unasked| log.at.as_second() <= unasked.as_second() + NOTICED_WITHIN)
                    && !written.is_empty()
                {
                    return Ok(Some(Crash::new(causes::killed(), Some(&log))));
                }
            }
        }
    }

    match report {
        Some(report) => explain(node, server, &report, "").await.map(Some),
        None => Ok(None),
    }
}

/// The log of the same run sometimes says what the report doesn't.
async fn explain(node: &Node, server: &Server, report: &Written, log: &str) -> Result<Crash, client::Error> {
    let text = read(node, server, &report.path).await?.unwrap_or_default();
    let cause = causes::recognise(&text)
        .or_else(|| causes::recognise(log))
        .unwrap_or_else(|| causes::unknown(&text));

    Ok(Crash::new(cause, Some(report)))
}

/// The newest of Minecraft's crash reports and Java's own.
async fn newest_report(node: &Node, server: &Server, root: &[FileObject]) -> Result<Option<Written>, client::Error> {
    let java = newest(root, "", |name| {
        name.starts_with("hs_err_pid") && name.ends_with(".log")
    });
    let game = if has_folder(root, "crash-reports") {
        let reports = files::list(node, server, "/crash-reports").await?;
        newest(&reports, "/crash-reports", |name| {
            name.starts_with("crash-") && name.ends_with(".txt")
        })
    } else {
        None
    };

    Ok(java.into_iter().chain(game).max_by_key(|report| report.at))
}

// Wings fails on a folder that isn't there, so it's looked for first.
fn has_folder(root: &[FileObject], name: &str) -> bool {
    root.iter().any(|file| file.directory && file.name == name)
}

fn newest(files: &[FileObject], folder: &str, wanted: impl Fn(&str) -> bool) -> Option<Written> {
    files
        .iter()
        .filter(|file| file.file && wanted(&file.name))
        .filter_map(|file| {
            Some(Written {
                path: format!("{folder}/{}", file.name),
                at: file.modified.parse().ok()?,
            })
        })
        .max_by_key(|file| file.at)
}

/// The end of the file, or nothing when it's too large to read.
async fn read(node: &Node, server: &Server, path: &str) -> Result<Option<String>, client::Error> {
    let Some(bytes) = files::contents(node, server, path, MAX_FILE).await? else {
        return Ok(None);
    };
    // Reports start with what matters and logs end with it, but only logs get this long.
    let tail = &bytes[bytes.len().saturating_sub(LOG_TAIL)..];
    let bytes = if path.ends_with("latest.log") { tail } else { &bytes };

    Ok(Some(causes::clean(&String::from_utf8_lossy(bytes))))
}

/// When the panel last emailed that the server stopped by itself after `since`. It only does that when it's sure.
pub async fn last_unasked(server: &Server, since: Timestamp) -> laravel::Result<Option<Timestamp>> {
    Ok(
        db::query!("SELECT alerted_at FROM server_watches WHERE server_id = {server.id} AND alerted_at >= {since}")
            .scalar::<Timestamp>()
            .await?,
    )
}
