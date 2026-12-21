//! Finds files by name, or by what's written in them. Wings can't search, so the panel walks the folders itself.
//! There's a limit on everything, since a server can hold hundreds of thousands of files.

use std::collections::VecDeque;
use std::time::Duration;

use laravel::prelude::*;
use laravel::stream::{self, StreamExt};
use serde::Serialize;
use tokio::time::{Instant, timeout_at};
use utoipa::ToSchema;

use super::normalize;
use crate::http::server_access::ClientServer;
use crate::permissions::Permission;
use crate::wings::files::{self, FileObject};

const MAX_TIME: Duration = Duration::from_secs(20);
const MAX_MATCHES: usize = 200;
const MAX_FOLDERS: usize = 3000;
/// How many files to read the text of, and how large each may be. Settings are much smaller.
const MAX_READS: usize = 1000;
const MAX_READ_SIZE: u64 = 1024 * 1024;
/// How many requests Wings gets at once.
const AT_ONCE: usize = 8;

const MAX_LINES: usize = 5;
const MAX_LINE_LENGTH: usize = 200;

const TEXT_EXTENSIONS: [&str; 24] = [
    "cfg",
    "conf",
    "config",
    "env",
    "hocon",
    "htm",
    "html",
    "ini",
    "js",
    "json",
    "json5",
    "jsonc",
    "lang",
    "lua",
    "mcmeta",
    "md",
    "properties",
    "sh",
    "sk",
    "snbt",
    "toml",
    "txt",
    "xml",
    "yaml",
];
/// Written by software and never by hand, in the thousands: the game's records of each player, and downloaded code.
const SKIPPED_FOLDERS: [&str; 7] = [
    "advancements",
    "cache",
    "libraries",
    "node_modules",
    "playerdata",
    "stats",
    "versions",
];

#[laravel::query]
pub struct SearchFiles {
    /// What to look for, ignoring case.
    #[validate(required, max_length(200))]
    query: String,
    /// Where to start, from the server's root.
    #[default = "/".to_owned()]
    #[validate(max_length(4096))]
    directory: String,
    /// Look inside text files instead of at names.
    #[default]
    contents: bool,
}

/// A line with the text in it.
#[derive(Debug, PartialEq, Eq, Serialize, ToSchema)]
pub struct LineMatch {
    /// Counted from 1.
    pub number: u32,
    /// The line, or the part of a long one around the text.
    pub text: String,
}

#[derive(Serialize, ToSchema)]
pub struct FileMatch {
    /// The folder it's in, from the server's root.
    pub directory: String,
    pub file: FileObject,
    /// The first few lines with the text, when looking inside files.
    pub lines: Vec<LineMatch>,
}

#[derive(Serialize, ToSchema)]
pub struct FileSearch {
    pub matches: Vec<FileMatch>,
    /// Whether it stopped before looking everywhere, because it found or read too much, or took too long.
    pub incomplete: bool,
}

/// Find files and folders by name, or text files by what's in them, in a folder and everything below it. A name query
/// with a `/` in it is matched against the whole path. Looking inside files also needs `file.read-content`, and leaves
/// out files over 1 MiB, ones that aren't settings or other text, and folders only software writes to.
#[utoipa::path(
    get,
    path = "/api/v1/servers/{server}/files/search", operation_id = "searchMyServerFiles",
    tag = "files",
    params(
        ("server" = String, Path, description = "The server's UUID or short id"),
        ("query" = String, Query, description = "What to look for, ignoring case"),
        ("directory" = Option<String>, Query, description = "Where to start (default `/`)"),
        ("contents" = Option<bool>, Query, description = "Look inside text files instead of at names"),
    ),
    responses(
        (status = 200, body = FileSearch),
        (status = 400, description = "There's nothing to look for"),
        (status = 403),
        (status = 404, description = "No such server, or no such directory"),
        (status = 409),
        (status = 502)
    )
)]
pub async fn index(
    access: ClientServer,
    Query(search): Query<SearchFiles>,
    request: Request,
) -> laravel::Result<Json<FileSearch>> {
    access.authorize(Permission::FileRead)?;
    if search.contents {
        access.authorize(Permission::FileReadContent)?;
        access
            .activity("server:file.search", &request)
            .property("query", &search.query)
            .property("directory", &search.directory)
            .log()
            .await?;
    }

    Ok(Json(walk(&access, &search).await?))
}

async fn walk(access: &ClientServer, search: &SearchFiles) -> laravel::Result<FileSearch> {
    let (node, server) = (&access.node, &access.server);
    let deadline = Instant::now() + MAX_TIME;
    let needle = search.query.trim().to_lowercase();
    let mut result = FileSearch {
        matches: Vec::new(),
        incomplete: false,
    };

    let start = normalize(&search.directory);
    // A folder that isn't there is worth an error here. Further down, it's one that was just deleted.
    let first = files::list(node, server, &start)
        .await
        .map_err(|error| files::error(node, server, error))?;
    let mut listings = vec![(start, first)];
    let mut folders = VecDeque::new();
    let (mut seen, mut read) = (1, 0);

    loop {
        let mut texts = Vec::new();
        for (directory, mut entries) in listings {
            entries.sort_by(|a, b| a.name.cmp(&b.name));
            for file in entries {
                let path = join(&directory, &file.name);
                // A link can point back up, which would go around forever.
                if file.directory && !file.symlink && !(search.contents && skipped(&file.name)) {
                    folders.push_back(path.clone());
                }
                if search.contents {
                    if is_text(&file) {
                        texts.push((directory.clone(), path, file));
                    }
                } else {
                    let name = if needle.contains('/') { &path } else { &file.name };
                    if name.to_lowercase().contains(&needle) {
                        result.matches.push(FileMatch {
                            directory: directory.clone(),
                            file,
                            lines: Vec::new(),
                        });
                    }
                }
            }
        }

        if texts.len() > MAX_READS - read {
            texts.truncate(MAX_READS - read);
            result.incomplete = true;
        }
        read += texts.len();
        let mut found = stream::iter(texts)
            .map(|(directory, path, file)| {
                let needle = &needle;
                async move {
                    let contents = files::contents(node, server, &path, MAX_READ_SIZE).await.ok()??;
                    let lines = matching_lines(&String::from_utf8_lossy(&contents), needle);
                    (!lines.is_empty()).then_some(FileMatch { directory, file, lines })
                }
            })
            .buffered(AT_ONCE);
        loop {
            match timeout_at(deadline, found.next()).await {
                Ok(Some(found)) => result.matches.extend(found),
                Ok(None) => break,
                Err(_) => {
                    result.incomplete = true;
                    return Ok(result);
                }
            }
        }
        drop(found);

        if result.matches.len() > MAX_MATCHES {
            result.matches.truncate(MAX_MATCHES);
            result.incomplete = true;
        }
        if folders.is_empty() || result.incomplete {
            return Ok(result);
        }
        if seen >= MAX_FOLDERS {
            result.incomplete = true;
            return Ok(result);
        }

        let next: Vec<String> = folders.drain(..folders.len().min(AT_ONCE * 4)).collect();
        seen += next.len();
        let listed = stream::iter(next)
            .map(|directory| async move {
                match files::list(node, server, &directory).await {
                    Ok(entries) => Some((directory, entries)),
                    Err(error) => {
                        tracing::debug!(server = server.id, %error, "couldn't search a folder");
                        None
                    }
                }
            })
            .buffered(AT_ONCE)
            .collect::<Vec<_>>();
        let Ok(listed) = timeout_at(deadline, listed).await else {
            result.incomplete = true;
            return Ok(result);
        };
        listings = listed.into_iter().flatten().collect();
    }
}

fn join(directory: &str, name: &str) -> String {
    if directory == "/" {
        format!("/{name}")
    } else {
        format!("{directory}/{name}")
    }
}

fn skipped(folder: &str) -> bool {
    SKIPPED_FOLDERS.contains(&folder)
}

fn is_text(file: &FileObject) -> bool {
    let name = file.name.to_lowercase();
    let known = match name.rsplit_once('.') {
        Some((_, extension)) => extension == "yml" || TEXT_EXTENSIONS.contains(&extension),
        None => file.mime.starts_with("text/"),
    };

    known && file.file && u64::try_from(file.size).is_ok_and(|size| size > 0 && size <= MAX_READ_SIZE)
}

/// The first few lines with `needle`, which is lowercase.
fn matching_lines(contents: &str, needle: &str) -> Vec<LineMatch> {
    contents
        .lines()
        .zip(1..)
        .filter_map(|(line, number)| {
            let at = line.to_lowercase().find(needle)?;
            Some(LineMatch {
                number,
                text: excerpt(line.trim_end(), at),
            })
        })
        .take(MAX_LINES)
        .collect()
}

/// The whole line, or the part around byte `at` of a long one, like minified JSON.
fn excerpt(line: &str, at: usize) -> String {
    let length = line.chars().count();
    if length <= MAX_LINE_LENGTH {
        return line.trim_start().to_owned();
    }
    // Lowercasing can move bytes around, so `at` is only roughly right for some letters.
    let before = line.char_indices().take_while(|(index, _)| *index < at).count();
    let start = before.saturating_sub(MAX_LINE_LENGTH / 4).min(length - MAX_LINE_LENGTH);
    let part: String = line.chars().skip(start).take(MAX_LINE_LENGTH).collect();

    format!(
        "{}{}{}",
        if start > 0 { "…" } else { "" },
        part.trim(),
        if start + MAX_LINE_LENGTH < length { "…" } else { "" }
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_lines_whatever_their_case() {
        let lines = matching_lines("motd=Hi\n  Max-Players=20\nother\nmax-players", "max-players");
        assert_eq!(
            lines,
            [
                LineMatch {
                    number: 2,
                    text: "Max-Players=20".to_owned()
                },
                LineMatch {
                    number: 4,
                    text: "max-players".to_owned()
                },
            ]
        );
        assert_eq!(matching_lines(&"a\n".repeat(50), "a").len(), MAX_LINES);
    }

    #[test]
    fn long_lines_are_cut_around_the_text() {
        let line = format!("{}needle{}", "é".repeat(500), "x".repeat(500));
        let text = &matching_lines(&line, "needle")[0].text;
        assert!(text.starts_with('…') && text.ends_with('…') && text.contains("needle"));
        assert!(text.chars().count() <= MAX_LINE_LENGTH + 2);

        let end = format!("{}needle", "x".repeat(500));
        assert!(matching_lines(&end, "needle")[0].text.ends_with("needle"));
    }
}
