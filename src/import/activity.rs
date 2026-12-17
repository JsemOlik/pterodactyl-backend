//! The activity log, streamed: it's usually the biggest table.

use std::net::{IpAddr, Ipv4Addr};

use laravel::db;
use laravel::model::row;
use laravel::stream::TryStreamExt;
use laravel::time::Timestamp;

use super::users::parse_uuid;
use super::{Report, Source};
use crate::models::{ActivityLog, ActivityLogSubject};

const BATCH: usize = 500;

#[derive(db::FromRow)]
struct OldActivity {
    id: u64,
    batch: Option<String>,
    event: String,
    ip: String,
    description: Option<String>,
    actor_type: Option<String>,
    actor_id: Option<u64>,
    properties: String,
    timestamp: Timestamp,
}

#[derive(db::FromRow)]
struct OldSubject {
    id: u64,
    activity_log_id: u64,
    subject_type: String,
    subject_id: u64,
}

pub async fn import(source: &Source, report: &mut Report) -> laravel::Result<()> {
    let mut cursor = db::query!(
        source.connection,
        "SELECT id, batch, event, ip, description, actor_type, actor_id, properties, timestamp FROM activity_logs \
         ORDER BY id"
    )
    .cursor_as::<OldActivity>();
    let mut rows = Vec::with_capacity(BATCH);
    let mut copied = 0;
    while let Some(activity) = cursor.try_next().await? {
        let batch = match activity.batch.as_deref() {
            Some(batch) => Some(parse_uuid(batch, || format!("activity {}", activity.id))?),
            None => None,
        };
        rows.push(row!(ActivityLog {
            id: activity.id,
            batch: batch,
            event: activity.event,
            // Old rows can hold anything a proxy sent; those don't say where the request came from.
            ip: activity
                .ip
                .trim()
                .parse::<IpAddr>()
                .unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED)),
            description: activity.description,
            actor_id: activity.actor_id.filter(|_| is_user(activity.actor_type.as_deref())),
            properties: serde_json::from_str::<serde_json::Value>(&activity.properties)
                .unwrap_or_else(|_| serde_json::json!({})),
            created_at: activity.timestamp,
        }));
        if rows.len() == BATCH {
            copied += ActivityLog::insert(std::mem::take(&mut rows)).await?;
        }
    }
    if !rows.is_empty() {
        copied += ActivityLog::insert(rows).await?;
    }
    report.count("activity log entries", copied as usize);

    let mut cursor = db::query!(
        source.connection,
        "SELECT id, activity_log_id, subject_type, subject_id FROM activity_log_subjects ORDER BY id"
    )
    .cursor_as::<OldSubject>();
    let mut rows = Vec::with_capacity(BATCH);
    while let Some(subject) = cursor.try_next().await? {
        rows.push(row!(ActivityLogSubject {
            id: subject.id,
            activity_log_id: subject.activity_log_id,
            subject_type: subject_type(&subject.subject_type),
            subject_id: subject.subject_id,
        }));
        if rows.len() == BATCH {
            ActivityLogSubject::insert(std::mem::take(&mut rows)).await?;
        }
    }
    if !rows.is_empty() {
        ActivityLogSubject::insert(rows).await?;
    }

    Ok(())
}

/// Actors are users, by their morph alias or, in rows from before the panel had aliases, their class.
fn is_user(actor_type: Option<&str>) -> bool {
    actor_type.is_some_and(|actor_type| subject_type(actor_type) == "user")
}

/// Our subject types are the old panel's morph aliases, except that its two names for a server's database are one.
/// Rows from before the aliases name the class instead.
fn subject_type(old: &str) -> String {
    let alias = match old.rsplit_once('\\') {
        Some((_, "UserSSHKey")) => "ssh_key".to_owned(),
        Some((_, class)) => {
            let mut alias = String::new();
            for (index, character) in class.chars().enumerate() {
                if character.is_ascii_uppercase() && index > 0 {
                    alias.push('_');
                }
                alias.push(character.to_ascii_lowercase());
            }
            alias
        }
        None => old.to_owned(),
    };

    if alias == "server_database" {
        "database".to_owned()
    } else {
        alias
    }
}

#[cfg(test)]
mod tests {
    use super::subject_type;

    #[test]
    fn old_subject_types_become_ours() {
        assert_eq!(subject_type("server"), "server");
        assert_eq!(subject_type("server_database"), "database");
        assert_eq!(subject_type("Pterodactyl\\Models\\Server"), "server");
        assert_eq!(subject_type("Pterodactyl\\Models\\User"), "user");
        assert_eq!(subject_type("Pterodactyl\\Models\\UserSSHKey"), "ssh_key");
    }
}
