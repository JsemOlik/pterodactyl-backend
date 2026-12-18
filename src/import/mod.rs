//! `p:import`: copies a Pterodactyl Panel 1.11 or 2.x database into this panel.
//!
//! Rows keep their ids, so the servers' UUIDs, the nodes' tokens and everything that points at them carry over and
//! Wings keeps working. Secrets the old panel encrypted are decrypted with its `APP_KEY` and stored under this panel's.
//! It all happens in one transaction, and only into a panel that has no data yet.

mod activity;
mod eggs;
mod nodes;
mod secrets;
mod servers;
mod users;

use std::fmt;

use laravel::db::{self, AssertSqlSafe, Connection};

use crate::settings::{General, Mail, Settings};

pub use secrets::Secrets;

/// The last migration of Pterodactyl Panel 1.11, the oldest release the importer reads.
const LATEST_V1_MIGRATION: &str = "2024_07_13_091852_clear_unused_allocation_notes";
/// Panel 2.x moved nests to tags with this migration.
const TAGS_MIGRATION: &str = "2026_08_20_000001_create_tags_tables";

/// The tables the importer fills, which must be empty, in the order the ids are reset.
const TABLES: [&str; 20] = [
    "users",
    "ssh_keys",
    "api_keys",
    "locations",
    "nodes",
    "allocations",
    "tags",
    "eggs",
    "egg_variables",
    "mounts",
    "servers",
    "server_variables",
    "subusers",
    "backups",
    "schedules",
    "tasks",
    "database_hosts",
    "databases",
    "activity_logs",
    "activity_log_subjects",
];

/// The old panel's database.
pub struct Source {
    connection: Connection,
    secrets: Secrets,
    version: Version,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Version {
    /// 1.11, where eggs are grouped in nests.
    V1,
    /// 2.x, where nests became tags.
    V2,
}

/// What was copied, and what wasn't.
#[derive(Default)]
pub struct Report {
    pub version: Option<Version>,
    /// Rows copied, by what they are.
    pub counts: Vec<(&'static str, u64)>,
    /// What was left behind, and why.
    pub notes: Vec<String>,
}

impl Report {
    fn count(&mut self, what: &'static str, count: usize) {
        self.counts.push((what, count as u64));
    }

    fn note(&mut self, note: impl Into<String>) {
        self.notes.push(note.into());
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::V1 => "1.11",
            Self::V2 => "2.x",
        })
    }
}

impl Source {
    /// Checks that `connection` holds a panel the importer can read, and that `app_key` is its key.
    pub async fn open(connection: Connection, app_key: &str) -> laravel::Result<Self> {
        let secrets = Secrets::new(app_key)?;
        let migrations = db::query!(connection, "SELECT migration FROM migrations")
            .select_as::<String>()
            .await
            .map_err(|error| {
                laravel::Error::msg(format!(
                    "That database doesn't look like a Pterodactyl Panel's: {error}"
                ))
            })?;
        if !migrations.iter().any(|migration| migration == LATEST_V1_MIGRATION) {
            return Err(laravel::Error::msg(
                "Update the old panel to 1.11 or later and run its migrations first: the importer reads 1.11 and 2.x.",
            ));
        }
        let version = if migrations.iter().any(|migration| migration == TAGS_MIGRATION) {
            Version::V2
        } else {
            Version::V1
        };

        Ok(Self {
            connection,
            secrets,
            version,
        })
    }

    pub fn version(&self) -> Version {
        self.version
    }

    /// Whether the old database has a column, for the few that differ between releases.
    async fn has_column(&self, table: &str, column: &str) -> laravel::Result<bool> {
        let count = db::query!(
            self.connection,
            "SELECT COUNT(*) FROM information_schema.columns \
             WHERE table_schema = DATABASE() AND table_name = {table} AND column_name = {column}"
        )
        .scalar::<i64>()
        .await?
        .unwrap_or(0);

        Ok(count > 0)
    }

    /// Decrypts one of the old panel's secrets, naming what it belongs to when it can't.
    fn decrypt(&self, payload: &str, what: impl FnOnce() -> String) -> laravel::Result<Option<String>> {
        self.secrets
            .decrypt(payload)
            .map_err(|reason| laravel::Error::msg(format!("The {} {reason}.", what())))
    }
}

/// Copies everything from `source` into this panel, which must have no data yet.
pub async fn run(source: &Source) -> laravel::Result<Report> {
    for table in TABLES {
        let any = db::default_connection()?
            .query(AssertSqlSafe(format!("SELECT EXISTS (SELECT 1 FROM {table})")))
            .scalar::<bool>()
            .await?
            .unwrap_or(false);
        if any {
            return Err(laravel::Error::msg(format!(
                "This panel already has data (in {table}). The importer only fills an empty panel: \
                 run it right after `laravel migrate` on a new database."
            )));
        }
    }

    let report = db::transaction(async |_| {
        let mut report = Report {
            version: Some(source.version),
            ..Report::default()
        };
        users::import(source, &mut report).await?;
        nodes::import(source, &mut report).await?;
        eggs::import(source, &mut report).await?;
        servers::import(source, &mut report).await?;
        activity::import(source, &mut report).await?;
        settings(source, &mut report).await?;
        reset_ids().await?;

        Ok(report)
    })
    .await?;

    Ok(report)
}

#[derive(db::FromRow)]
struct OldSetting {
    key: String,
    value: Option<String>,
}

/// The settings that mean the same here: the panel's name and its SMTP server. The rest are counted in a note.
async fn settings(source: &Source, report: &mut Report) -> laravel::Result<()> {
    let rows = db::query!(source.connection, "SELECT `key`, value FROM settings")
        .select_as::<OldSetting>()
        .await?;
    let mut values: std::collections::HashMap<String, String> = rows
        .into_iter()
        .filter_map(|row| {
            let key = row.key.strip_prefix("settings::")?.to_owned();
            // The old panel stored null as text.
            let value = row
                .value
                .filter(|value| !matches!(value.to_lowercase().as_str(), "null" | "(null)"))?;
            Some((key, value))
        })
        .collect();
    let mut take = |key: &str| values.remove(key).filter(|value| !value.trim().is_empty());

    if let Some(name) = take("app:name") {
        let general = General {
            name: Some(name),
            ..Settings::load().await?.general
        };
        Settings::save_general(&general).await?;
    }

    let host = take("mail:mailers:smtp:host");
    let port = take("mail:mailers:smtp:port").and_then(|port| port.parse().ok());
    let encryption = take("mail:mailers:smtp:encryption");
    let username = take("mail:mailers:smtp:username");
    let password = take("mail:mailers:smtp:password");
    let from_address = take("mail:from:address");
    let from_name = take("mail:from:name");
    if host.is_some() || from_address.is_some() {
        let password = match password {
            Some(password) => source
                .decrypt(&password, || "SMTP password".to_owned())?
                .filter(|password| !password.is_empty())
                .as_deref()
                .map(laravel::crypt::encrypt_string)
                .transpose()?,
            None => None,
        };
        Settings::save_mail(&Mail {
            host,
            port,
            // Laravel PHP's `tls` meant STARTTLS, and `ssl` TLS from the first byte.
            encryption: Some(
                match encryption.as_deref().map(str::to_lowercase).as_deref() {
                    Some("ssl") => "tls",
                    Some("tls") => "starttls",
                    _ => "none",
                }
                .to_owned(),
            ),
            username,
            password,
            from_address,
            from_name,
        })
        .await?;
    }

    let left = values.len();
    if left > 0 {
        report.note(format!(
            "{left} other panel settings (like reCAPTCHA and 2FA requirements) weren't copied. Set them again in \
             this panel's admin settings or configuration."
        ));
    }

    Ok(())
}

/// Rows were written with their old ids, so each table's next id starts after the highest one.
async fn reset_ids() -> laravel::Result<()> {
    let connection = db::default_connection()?;
    for table in TABLES {
        connection
            .query(AssertSqlSafe(format!(
                "SELECT setval(pg_get_serial_sequence('{table}', 'id'), COALESCE(MAX(id), 1), MAX(id) IS NOT NULL) \
                 FROM {table}"
            )))
            .statement()
            .await?;
    }

    Ok(())
}

/// `NULL` timestamps were allowed on the old panel's tables; they become the time of the import.
fn or_now(timestamp: Option<laravel::time::Timestamp>) -> laravel::time::Timestamp {
    timestamp.unwrap_or_else(|| laravel::now().timestamp())
}

/// Parses one of the old panel's JSON text columns, naming the row when it isn't JSON.
fn json<T: serde::de::DeserializeOwned>(text: &str, what: impl FnOnce() -> String) -> laravel::Result<T> {
    serde_json::from_str(text).map_err(|error| laravel::Error::msg(format!("The {} isn't valid JSON: {error}", what())))
}

/// Rows in batches small enough for one insert each.
fn chunks<T>(mut rows: Vec<T>) -> Vec<Vec<T>> {
    let mut batches = Vec::new();
    while !rows.is_empty() {
        let rest = rows.split_off(rows.len().min(500));
        batches.push(std::mem::replace(&mut rows, rest));
    }

    batches
}
