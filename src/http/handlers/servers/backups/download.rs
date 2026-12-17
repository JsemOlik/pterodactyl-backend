use laravel::config::Section;
use laravel::prelude::*;

use super::{BackupParams, find};
use crate::config::backups::Backups;
use crate::http::handlers::servers::files::download::SignedUrl;
use crate::http::server_access::ClientServer;
use crate::models::BackupDisk;
use crate::permissions::Permission;
use crate::s3::Bucket;
use crate::wings::jwt;

/// Get a one-time URL to download a finished backup.
#[utoipa::path(
    get,
    path = "/api/v1/servers/{server}/backups/{backup}/download", operation_id = "getMyServerBackupDownload",
    tag = "backups",
    params(
        ("server" = String, Path, description = "The server's UUID or short id"),
        ("backup" = String, Path, description = "The backup's UUID"),
    ),
    responses(
        (status = 200, body = SignedUrl),
        (status = 403),
        (status = 404),
        (status = 409, description = "The backup isn't finished, or failed")
    )
)]
pub async fn show(
    access: ClientServer,
    backups: Section<Backups>,
    Params(params): Params<BackupParams>,
    request: Request,
) -> laravel::Result<Json<SignedUrl>> {
    access.authorize(Permission::BackupDownload)?;
    let backup = find(&access, &params).await?;
    if !backup.is_complete() {
        return Err(laravel::abort_with(409, "Only finished backups can be downloaded."));
    }

    let url = match backup.disk {
        BackupDisk::Wings => {
            let token = jwt::backup_download(&access.node, &access.user, access.server.uuid, backup.uuid)?;
            format!("{}/download/backup?token={token}", access.node.connection_address())
        }
        BackupDisk::S3 => Bucket::from_config(&backups)?.download_url(&backup.object_key(&access.server), 5 * 60),
    };
    access
        .activity("server:backup.download", &request)
        .subject(&backup)
        .property("name", &backup.name)
        .log()
        .await?;

    Ok(Json(SignedUrl { url }))
}
