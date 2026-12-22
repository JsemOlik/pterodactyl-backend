//! Wings reporting how a backup or a restore went.

use laravel::config::Section;
use laravel::http::NoContent;
use laravel::http::client;
use laravel::model::update;
use laravel::prelude::*;
use laravel::str::Uuid;
use laravel::time::Timestamp;
use laravel::validation::{ValidRequest, invalid};

use crate::activity::Activity;
use crate::alerts;
use crate::config::backups::Backups;
use crate::jobs::PruneBackups;
use crate::models::{Backup, BackupDisk, Node, Server, ServerStatus};
use crate::s3::{self, Bucket, UploadedPart};

#[laravel::input]
// The route's node-token guard has already checked who sent it.
#[validate(anyone)]
pub struct BackupResult {
    #[validate(required)]
    successful: bool,
    checksum: Option<String>,
    checksum_type: Option<String>,
    size: Option<i64>,
    /// The parts Wings uploaded to S3, for an S3 backup.
    #[serde(default)]
    parts: Option<Vec<BackupPart>>,
}

#[laravel::input]
pub struct BackupPart {
    #[validate(required)]
    etag: String,
    #[validate(required, min_value(1), max_value(10_000))]
    part_number: u32,
}

/// Wings finished a backup, or gave up on it.
pub async fn store(
    Authenticated(node): Authenticated<Node>,
    backups: Section<Backups>,
    Params(uuid): Params<String>,
    result: ValidRequest<BackupResult>,
) -> laravel::Result<NoContent> {
    let (mut backup, server) = find_on_node(&node, &uuid).await?;
    if !backup.is_pending() {
        return Err(laravel::abort_with(
            409,
            "This backup's result has already been reported.",
        ));
    }

    let checksum = if result.successful {
        match (&result.checksum, &result.checksum_type) {
            (Some(checksum), Some(kind)) => Some(format!("{kind}:{checksum}")),
            _ => invalid!(checksum => "A successful backup needs its checksum and checksum_type."),
        }
    } else {
        None
    };
    let finished = match backup.disk {
        BackupDisk::Wings => Ok(()),
        BackupDisk::S3 => finish_upload(&backups, &backup, &server, &result).await?,
    };
    let successful = result.successful && finished.is_ok();
    update!(backup {
        is_successful: successful,
        // A failed backup is unlocked, so it can be deleted.
        is_locked: successful && backup.is_locked,
        checksum: checksum.filter(|_| successful),
        bytes: if successful { result.size.unwrap_or(0) } else { 0 },
        completed_at: Some(Timestamp::now()),
    })
    .await?;

    Activity::event(
        if successful {
            "server:backup.complete"
        } else {
            "server:backup.fail"
        },
        result.request(),
    )
    .subject(&server)
    .subject(&backup)
    .property("name", &backup.name)
    .log()
    .await?;

    if successful
        && let Some(task_id) = backup.task_id
        && let Err(error) = (PruneBackups { task_id }).dispatch().await
    {
        tracing::warn!(backup = backup.id, ?error, "couldn't clean up after a scheduled backup");
    }
    if !successful && let Err(error) = alerts::backup_failed(&server, Some(&backup.name)).await {
        tracing::warn!(backup = backup.id, ?error, "couldn't email about a failed backup");
    }

    // Wings logs the refusal, so whoever reads its log sees why the upload was thrown away.
    finished.map_err(s3::error)?;

    Ok(NoContent)
}

/// Joins the parts of a successful upload, or throws away the parts of a failed one. The outer error is a bad
/// report; the inner one S3 refusing to finish, which fails the backup.
async fn finish_upload(
    backups: &Backups,
    backup: &Backup,
    server: &Server,
    result: &BackupResult,
) -> laravel::Result<Result<(), client::Error>> {
    let bucket = Bucket::from_config(backups)?;
    let key = backup.object_key(server);
    let Some(upload_id) = &backup.upload_id else {
        if result.successful {
            invalid!(parts => "This backup's upload was never started.");
        }
        return Ok(Ok(()));
    };

    if !result.successful {
        if let Err(error) = bucket.abort_multipart_upload(&key, upload_id).await {
            tracing::warn!(backup = backup.id, %error, "couldn't abort a failed backup's upload");
        }
        return Ok(Ok(()));
    }
    let parts = match &result.parts {
        Some(parts) if !parts.is_empty() => parts,
        _ => invalid!(parts => "A successful S3 backup needs the parts Wings uploaded."),
    };
    let parts: Vec<UploadedPart> = parts
        .iter()
        .map(|part| UploadedPart {
            etag: part.etag.clone(),
            part_number: part.part_number,
        })
        .collect();
    let completed = bucket.complete_multipart_upload(&key, upload_id, &parts).await;
    if completed.is_err() {
        let _ = bucket.abort_multipart_upload(&key, upload_id).await;
    }

    Ok(completed)
}

#[laravel::input]
#[validate(anyone)]
pub struct RestoreResult {
    #[validate(required)]
    successful: bool,
}

/// Wings finished restoring a backup, so the server can be used again.
pub async fn restore(
    Authenticated(node): Authenticated<Node>,
    Params(uuid): Params<String>,
    result: ValidRequest<RestoreResult>,
) -> laravel::Result<NoContent> {
    let (backup, mut server) = find_on_node(&node, &uuid).await?;
    if server.status == Some(ServerStatus::RestoringBackup) {
        update!(server {
            status: None::<ServerStatus>
        })
        .await?;
    }

    Activity::event(
        if result.successful {
            "server:backup.restore-complete"
        } else {
            "server:backup.restore-failed"
        },
        result.request(),
    )
    .subject(&server)
    .subject(&backup)
    .property("name", &backup.name)
    .log()
    .await?;

    Ok(NoContent)
}

/// The backup and its server, when the server is on the node asking. Others look like they don't exist.
pub(super) async fn find_on_node(node: &Node, uuid: &str) -> laravel::Result<(Backup, Server)> {
    let uuid = uuid.parse::<Uuid>().map_err(|_| laravel::abort(404))?;
    let backup = Backup::first_where(Backup::uuid.eq(uuid))
        .await?
        .ok_or_else(|| laravel::abort(404))?;
    let server = Server::find_or_fail(backup.server_id).await?;
    if server.node_id != node.id {
        return Err(laravel::abort(404));
    }

    Ok((backup, server))
}
