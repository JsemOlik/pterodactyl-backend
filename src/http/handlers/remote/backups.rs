//! Wings reporting how a backup or a restore went.

use laravel::http::NoContent;
use laravel::model::update;
use laravel::prelude::*;
use laravel::str::Uuid;
use laravel::time::Timestamp;
use laravel::validation::{ValidRequest, invalid};

use crate::activity::Activity;
use crate::models::{Backup, Node, Server, ServerStatus};

#[laravel::input]
// The route's node-token guard has already checked who sent it.
#[validate(anyone)]
pub struct BackupResult {
    #[validate(required)]
    successful: bool,
    checksum: Option<String>,
    checksum_type: Option<String>,
    size: Option<i64>,
    /// The S3 parts Wings uploaded. Accepted, and unused until S3 backups are supported.
    #[serde(default)]
    #[allow(dead_code)]
    parts: Option<serde_json::Value>,
}

/// Wings finished a backup, or gave up on it.
pub async fn store(
    Authenticated(node): Authenticated<Node>,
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
    update!(backup {
        is_successful: result.successful,
        // A failed backup is unlocked, so it can be deleted.
        is_locked: result.successful && backup.is_locked,
        checksum,
        bytes: if result.successful { result.size.unwrap_or(0) } else { 0 },
        completed_at: Some(Timestamp::now()),
    })
    .await?;

    Activity::event(
        if result.successful {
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

    Ok(NoContent)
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
async fn find_on_node(node: &Node, uuid: &str) -> laravel::Result<(Backup, Server)> {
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
