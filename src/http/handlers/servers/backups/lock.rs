//! Locked backups can't be deleted, by hand or to make room for new ones.

use laravel::model::update;
use laravel::prelude::*;

use super::{BackupParams, BackupResource, find};
use crate::http::server_access::ClientServer;
use crate::permissions::Permission;

/// Lock a backup.
#[utoipa::path(
    put,
    path = "/api/v1/servers/{server}/backups/{backup}/lock", operation_id = "lockMyServerBackup",
    tag = "backups",
    params(
        ("server" = String, Path, description = "The server's UUID or short id"),
        ("backup" = String, Path, description = "The backup's UUID"),
    ),
    responses(
        (status = 200, body = BackupResource),
        (status = 403),
        (status = 404),
        (status = 409, description = "The backup failed")
    )
)]
pub async fn update(
    access: ClientServer,
    Params(params): Params<BackupParams>,
    request: Request,
) -> laravel::Result<Json<BackupResource>> {
    set(access, params, request, true).await
}

/// Unlock a backup.
#[utoipa::path(
    delete,
    path = "/api/v1/servers/{server}/backups/{backup}/lock", operation_id = "unlockMyServerBackup",
    tag = "backups",
    params(
        ("server" = String, Path, description = "The server's UUID or short id"),
        ("backup" = String, Path, description = "The backup's UUID"),
    ),
    responses((status = 200, body = BackupResource), (status = 403), (status = 404))
)]
pub async fn destroy(
    access: ClientServer,
    Params(params): Params<BackupParams>,
    request: Request,
) -> laravel::Result<Json<BackupResource>> {
    set(access, params, request, false).await
}

async fn set(
    access: ClientServer,
    params: BackupParams,
    request: Request,
    locked: bool,
) -> laravel::Result<Json<BackupResource>> {
    // Locking guards against deletion, so it takes the permission to delete.
    access.authorize(Permission::BackupDelete)?;
    let mut backup = find(&access, &params).await?;
    if locked && backup.is_failed() {
        return Err(laravel::abort_with(409, "A failed backup can't be locked."));
    }

    if backup.is_locked != locked {
        update!(backup { is_locked: locked }).await?;
        access
            .activity(
                if locked {
                    "server:backup.lock"
                } else {
                    "server:backup.unlock"
                },
                &request,
            )
            .subject(&backup)
            .property("name", &backup.name)
            .log()
            .await?;
    }

    Ok(Json(BackupResource::from(&backup)))
}
