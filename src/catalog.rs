//! Bundled templates and the public egg catalog at eggs.pterodactyl.io.
//!
//! The catalog's index lists every egg in Pterodactyl's egg repositories, with a link to its file on GitHub. The
//! index is cached for an hour; egg files are downloaded when one is imported.

use laravel::cache;
use laravel::http::client::{self, reqwest};
use laravel::prelude::*;
use serde::{Deserialize, Serialize};

/// Stable IDs only. Never resolve a client-supplied path on disk.
pub const MANAGED: &[(&str, &str)] = &[
    ("managed:postgres-17", include_str!("../eggs/managed-postgres-17.json")),
    (
        "managed:mariadb-11.8",
        include_str!("../eggs/managed-mariadb-11.8.json"),
    ),
    ("managed:redis-7", include_str!("../eggs/managed-redis-7.json")),
];

pub fn parse_managed(json: &str) -> laravel::Result<crate::ptdl::EggFile> {
    let value = serde_json::from_str(json).map_err(|_| laravel::abort(500))?;
    let file = crate::ptdl::parse(value).map_err(|_| laravel::abort(500))?;
    if crate::workloads::managed_engine(&file.features).is_none() {
        return Err(laravel::abort(500));
    }
    Ok(file)
}

pub const INDEX_URL: &str = "https://eggs.pterodactyl.io/api/eggs.json";

const CACHE_KEY: &str = "egg_catalog:v1";

/// An egg in the catalog.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub description: String,
    /// `games`, `applications` or `generic`, or empty.
    pub category: String,
    pub download_url: String,
}

impl Entry {
    /// The egg's page on eggs.pterodactyl.io.
    pub fn source_url(&self) -> String {
        let id: String = url_escape(&self.id);
        format!("https://eggs.pterodactyl.io/egg/{id}")
    }
}

/// The catalog's eggs, from the cache when it's fresh.
pub async fn entries() -> laravel::Result<Vec<Entry>> {
    cache::remember(CACHE_KEY, 1.hour(), async || {
        let response = fetch(INDEX_URL).await?;
        let index: serde_json::Value = response.json().map_err(|_| invalid_index())?;
        parse_index(&index)
    })
    .await
}

/// Drops the cached index, so the next listing downloads it again.
pub async fn refresh() -> laravel::Result<()> {
    cache::forget(CACHE_KEY).await?;

    Ok(())
}

/// The catalog egg with this id.
pub async fn find(id: &str) -> laravel::Result<Option<Entry>> {
    Ok(entries().await?.into_iter().find(|entry| entry.id == id))
}

/// Downloads an egg's file.
pub async fn download(entry: &Entry) -> laravel::Result<serde_json::Value> {
    if !is_official(&entry.download_url) {
        return Err(laravel::abort_with(
            502,
            "This catalog egg doesn't link to an official Pterodactyl file.",
        ));
    }

    let response = fetch(&entry.download_url).await?;
    response
        .json()
        .map_err(|_| laravel::abort_with(502, "This catalog egg's file isn't valid JSON."))
}

async fn fetch(url: &str) -> laravel::Result<client::Response> {
    let response = client::get(url)
        .accept_json()
        .timeout(10.seconds())
        // The catalog and GitHub answer directly; following a redirect could lead anywhere.
        .configure_transport(|transport| transport.redirect(reqwest::redirect::Policy::none()))
        .await
        .map_err(|_| {
            laravel::abort_with(
                502,
                "Couldn't reach the Pterodactyl egg catalog. Try again in a moment.",
            )
        })?;

    if !response.successful() {
        return Err(laravel::abort_with(
            502,
            format!(
                "The Pterodactyl egg catalog answered with {}. Try again in a moment.",
                response.status()
            ),
        ));
    }

    Ok(response)
}

fn invalid_index() -> laravel::Error {
    laravel::abort_with(502, "The Pterodactyl egg catalog sent an index this panel can't read.")
}

/// Reads the index. Entries missing a field, or linking anywhere but Pterodactyl's GitHub, are skipped.
pub fn parse_index(index: &serde_json::Value) -> laravel::Result<Vec<Entry>> {
    let items = index.as_array().ok_or_else(invalid_index)?;

    let entries: Vec<Entry> = items.iter().filter_map(parse_entry).collect();
    if !items.is_empty() && entries.is_empty() {
        return Err(invalid_index());
    }

    Ok(entries)
}

fn parse_entry(item: &serde_json::Value) -> Option<Entry> {
    let text = |key: &str| item.get(key).and_then(serde_json::Value::as_str);
    let id = text("id").filter(|id| !id.is_empty() && id.len() <= 255)?;
    let name = text("name").filter(|name| !name.is_empty())?;
    let download_url = text("downloadUrl").filter(|url| is_official(url))?;

    Some(Entry {
        id: id.to_owned(),
        name: name.to_owned(),
        description: text("description").unwrap_or_default().to_owned(),
        category: text("category").unwrap_or_default().to_owned(),
        download_url: download_url.to_owned(),
    })
}

/// Whether a URL points at a file in one of Pterodactyl's GitHub repositories.
pub fn is_official(url: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(url) else {
        return false;
    };

    url.scheme() == "https"
        && url.host_str() == Some("raw.githubusercontent.com")
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
        && url.path().starts_with("/pterodactyl/")
        && !url.path().contains("/../")
}

fn url_escape(value: &str) -> String {
    value
        .bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => char::from(byte).to_string(),
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_pterodactyl_github_files_are_official() {
        assert!(is_official(
            "https://raw.githubusercontent.com/pterodactyl/game-eggs/main/rust/egg-rust.json"
        ));

        for url in [
            "http://raw.githubusercontent.com/pterodactyl/game-eggs/main/a.json",
            "https://raw.githubusercontent.com/someone/game-eggs/main/a.json",
            "https://raw.githubusercontent.com:8443/pterodactyl/game-eggs/main/a.json",
            "https://user@raw.githubusercontent.com/pterodactyl/game-eggs/main/a.json",
            "https://raw.githubusercontent.com/pterodactyl/game-eggs/main/a.json?token=1",
            "https://raw.githubusercontent.com/pterodactyl/game-eggs/main/a.json#x",
            "https://evil.example/pterodactyl/a.json",
            "not a url",
        ] {
            assert!(!is_official(url), "{url} should not be official");
        }
    }

    #[test]
    fn bad_entries_are_skipped() {
        let index = serde_json::json!([
            { "id": "games-rust", "name": "Rust", "category": "games",
              "downloadUrl": "https://raw.githubusercontent.com/pterodactyl/game-eggs/main/rust/egg-rust.json" },
            { "id": "", "name": "No id", "downloadUrl": "https://raw.githubusercontent.com/pterodactyl/x/a.json" },
            { "id": "elsewhere", "name": "Elsewhere", "downloadUrl": "https://example.com/a.json" },
            "not an object",
        ]);

        let entries = parse_index(&index).unwrap();

        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].id, "games-rust");
        assert_eq!(entries[0].description, "");
        assert_eq!(entries[0].source_url(), "https://eggs.pterodactyl.io/egg/games-rust");
    }

    #[test]
    fn an_index_with_nothing_usable_is_refused() {
        assert!(parse_index(&serde_json::json!({ "eggs": [] })).is_err());
        assert!(parse_index(&serde_json::json!([{ "id": "x" }])).is_err());
        assert!(parse_index(&serde_json::json!([])).unwrap().is_empty());
    }
}
