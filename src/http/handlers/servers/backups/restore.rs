use laravel::config::Section;
use laravel::http::NoContent;
use laravel::model::update;
use laravel::prelude::*;
use laravel::validation::ValidRequest;
use utoipa::ToSchema;

use super::{BackupParams, find};
use crate::config::backups::Backups;
use crate::http::server_access::ClientServer;
use crate::models::{BackupDisk, ServerStatus};
use crate::permissions::Permission;
use crate::s3::Bucket;
use crate::wings;

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct RestoreBackup {
    /// Delete every file first, so only the backup's files are left. Otherwise files the backup doesn't have stay.
    #[validate(required)]
    truncate: bool,
}

/// Replace the server's files with a backup's. The server can't be used until Wings finishes.
#[utoipa::path(
    post,
    path = "/api/v1/servers/{server}/backups/{backup}/restore", operation_id = "restoreMyServerBackup",
    tag = "backups",
    params(
        ("server" = String, Path, description = "The server's UUID or short id"),
        ("backup" = String, Path, description = "The backup's UUID"),
    ),
    request_body = RestoreBackup,
    responses(
        (status = 204),
        (status = 403),
        (status = 404),
        (status = 409, description = "The backup isn't finished, or the server is busy"),
        (status = 502)
    )
)]
pub async fn store(
    mut access: ClientServer,
    backups: Section<Backups>,
    Params(params): Params<BackupParams>,
    input: ValidRequest<RestoreBackup>,
) -> laravel::Result<NoContent> {
    access.authorize(Permission::BackupRestore)?;
    let backup = find(&access, &params).await?;
    if !backup.is_complete() {
        return Err(laravel::abort_with(409, "Only finished backups can be restored."));
    }
    // Wings waits up to two minutes for the server to stop before it downloads, so the link outlives that.
    let download_url = match backup.disk {
        BackupDisk::Wings => None,
        BackupDisk::S3 => {
            Some(Bucket::from_config(&backups)?.download_url(&backup.object_key(&access.server), 15 * 60))
        }
    };

    let node = access.node.clone();
    let server = &mut access.server;
    update!(server {
        status: Some(ServerStatus::RestoringBackup)
    })
    .await?;
    if let Err(error) = wings::restore_backup(&node, server, &backup, input.truncate, download_url.as_deref()).await {
        update!(server {
            status: None::<ServerStatus>
        })
        .await?;
        return Err(wings::error(&node, server, error));
    }

    access
        .activity("server:backup.restore", input.request())
        .subject(&backup)
        .property("name", &backup.name)
        .property("truncate", input.truncate)
        .log()
        .await?;

    Ok(NoContent)
}
