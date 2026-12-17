//! Starting and deleting backups, for people (the backups API) and for schedules alike.

use laravel::db;
use laravel::model::{create, update};
use laravel::prelude::*;
use laravel::rate_limit::{self, Limit};
use laravel::time::Timestamp;

use crate::config::backups::Backups;
use crate::models::{Backup, BackupDisk, Node, Server};
use crate::s3::{self, Bucket};
use crate::wings;

pub struct NewBackup {
    pub name: Option<String>,
    pub is_locked: bool,
    pub ignored_files: Vec<String>,
}

pub struct Started {
    pub backup: Backup,
    /// The oldest unlocked backups deleted to make room, when the server was at its limit.
    pub rotated: Vec<Backup>,
}

/// Starts a backup on Wings. At the server's limit it's refused, unless `rotate` is set (for schedules, as in the
/// PHP panel): then the oldest unlocked backups are deleted to make room once Wings has accepted the new one.
pub async fn start(
    config: &Backups,
    node: &Node,
    server: &Server,
    new: NewBackup,
    rotate: bool,
) -> laravel::Result<Started> {
    if server.backup_limit <= 0 {
        return Err(laravel::abort_with(409, "This server can't have backups."));
    }
    let disk = config.disk();
    if disk == BackupDisk::S3 {
        Bucket::from_config(config)?;
    }

    // Counted per server and kept when backups are deleted, so deleting can't get around it.
    let throttle = (config.throttle_period > 0 && config.throttle_limit > 0).then(|| {
        (
            format!("backups:{}", server.id),
            Limit::per(config.throttle_limit, config.throttle_period.seconds()),
        )
    });
    if let Some((key, limit)) = &throttle {
        rate_limit::check(key, *limit).await??;
    }

    let name = new
        .name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| format!("Backup at {}", laravel::now().strftime("%Y-%m-%d %H:%M:%S UTC")));
    let ignored_files: Vec<String> = new
        .ignored_files
        .iter()
        .map(|pattern| pattern.trim().to_owned())
        .filter(|pattern| !pattern.is_empty())
        .collect();
    let limit = u64::try_from(server.backup_limit).unwrap_or(0);

    let (mut backup, rotated) = db::transaction(async |_| {
        // One backup decision per server at a time, so two requests can't both take the last slot.
        Server::query()
            .filter(Server::id.eq(server.id))
            .lock_for_update()
            .first()
            .await?;
        let used = Backup::query()
            .filter(Backup::server_id.eq(server.id) & (Backup::completed_at.is_null() | Backup::is_successful.eq(true)))
            .count()
            .await?;

        let mut rotated = Vec::new();
        if used >= limit {
            let full = || {
                laravel::abort_with(
                    409,
                    format!(
                        "This server can have {} backups at most. Delete one to make room.",
                        server.backup_limit
                    ),
                )
            };
            if !rotate {
                return Err(full());
            }
            let needed = used - limit + 1;
            rotated = Backup::query()
                .filter(
                    Backup::server_id.eq(server.id)
                        & Backup::is_locked.eq(false)
                        & (Backup::completed_at.is_null() | Backup::is_successful.eq(true)),
                )
                .order_by(Backup::created_at)
                .order_by(Backup::id)
                .limit(needed)
                .get()
                .await?;
            if (rotated.len() as u64) < needed {
                return Err(full());
            }
        }

        let backup = create!(Backup {
            server_id: server.id,
            uuid: laravel::str::uuid(),
            name: &name,
            ignored_files: laravel::db::Json(ignored_files.clone()),
            disk,
            is_locked: new.is_locked,
        })
        .await?;

        Ok((backup, rotated))
    })
    .await?;

    if let Err(error) = wings::create_backup(node, server, &backup).await {
        // The same state Wings reports for a backup that failed.
        update!(backup {
            is_successful: false,
            is_locked: false,
            completed_at: Some(Timestamp::now()),
        })
        .await?;
        return Err(wings::error(node, server, error));
    }
    if let Some((key, limit)) = &throttle {
        rate_limit::hit(key, *limit).await?;
    }

    let mut deleted = Vec::new();
    for old in rotated {
        // Re-read it: it may have been deleted or locked since it was picked.
        let Some(current) = Backup::find(old.id).await? else {
            continue;
        };
        if current.is_locked {
            continue;
        }
        // The new backup is already running, so a server left one over its limit beats failing it.
        match delete(config, node, server, current.clone()).await {
            Ok(()) => deleted.push(current),
            Err(error) => tracing::warn!(backup = current.id, ?error, "couldn't rotate out an old backup"),
        }
    }

    Ok(Started {
        backup,
        rotated: deleted,
    })
}

/// Deletes the backup's archive, then its row. The archive goes first, so the row stays if the node or bucket
/// refuses.
pub async fn delete(config: &Backups, node: &Node, server: &Server, backup: Backup) -> laravel::Result<()> {
    match backup.disk {
        BackupDisk::Wings => wings::delete_backup(node, server, &backup)
            .await
            .map_err(|error| wings::error(node, server, error))?,
        BackupDisk::S3 => {
            let bucket = Bucket::from_config(config)?;
            let key = backup.object_key(server);
            if let (true, Some(upload_id)) = (backup.is_pending(), &backup.upload_id) {
                // Best effort: S3 drops abandoned parts by itself if the bucket has a lifecycle rule for it.
                if let Err(error) = bucket.abort_multipart_upload(&key, upload_id).await {
                    tracing::warn!(backup = backup.id, %error, "couldn't abort a backup's upload");
                }
            }
            bucket.delete_object(&key).await.map_err(s3::error)?;
        }
    }
    backup.delete().await?;

    Ok(())
}
