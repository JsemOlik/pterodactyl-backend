//! Archives of a server's files, made by Wings.

pub mod download;
pub mod lock;
pub mod restore;

use laravel::config::Section;
use laravel::http::NoContent;
use laravel::prelude::*;
use laravel::str::Uuid;
use laravel::time::Timestamp;
use laravel::validation::ValidRequest;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::backups::{self, Started};
use crate::config::backups::Backups;
use crate::http::server_access::{ClientServer, ServerAccess};
use crate::models::{Backup, BackupDisk};
use crate::permissions::Permission;

#[derive(Serialize, ToSchema)]
#[schema(as = Backup)]
pub struct BackupResource {
    #[schema(value_type = String, format = Uuid)]
    pub uuid: Uuid,
    pub name: String,
    pub ignored_files: Vec<String>,
    pub disk: BackupDisk,
    /// `pending` until Wings reports back.
    pub state: BackupState,
    /// Locked backups can't be deleted, by hand or to make room.
    pub is_locked: bool,
    /// `sha1:…`, once it's complete.
    pub checksum: Option<String>,
    pub bytes: i64,
    #[schema(value_type = Option<String>, format = DateTime)]
    pub completed_at: Option<Timestamp>,
    #[schema(value_type = String, format = DateTime)]
    pub created_at: Timestamp,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum BackupState {
    Pending,
    Complete,
    Failed,
}

impl From<&Backup> for BackupResource {
    fn from(backup: &Backup) -> Self {
        Self {
            uuid: backup.uuid,
            name: backup.name.clone(),
            ignored_files: backup.ignored_files.0.clone(),
            disk: backup.disk,
            state: if backup.is_pending() {
                BackupState::Pending
            } else if backup.is_successful {
                BackupState::Complete
            } else {
                BackupState::Failed
            },
            is_locked: backup.is_locked,
            checksum: backup.checksum.clone(),
            bytes: backup.bytes,
            completed_at: backup.completed_at,
            created_at: backup.created_at,
        }
    }
}

/// The server's backups, newest first.
#[utoipa::path(
    get,
    path = "/api/v1/servers/{server}/backups", operation_id = "listMyServerBackups",
    tag = "backups",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    responses((status = 200, body = Vec<BackupResource>), (status = 403), (status = 404), (status = 409))
)]
pub async fn index(access: ClientServer) -> laravel::Result<Json<Vec<BackupResource>>> {
    access.authorize(Permission::BackupRead)?;

    let backups = Backup::query()
        .filter(Backup::server_id.eq(access.server.id))
        .order_by(Backup::created_at.desc())
        .order_by(Backup::id.desc())
        .get()
        .await?;

    Ok(Json(backups.iter().map(BackupResource::from).collect()))
}

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct NewBackup {
    /// Defaults to "Backup at" and the time.
    #[validate(max_length(191))]
    name: Option<String>,
    /// Lock it straight away, so it can't be deleted until it's unlocked.
    #[serde(default)]
    is_locked: bool,
    /// Paths to leave out, one pattern each, like `logs/` or `*.log`.
    #[serde(default)]
    #[validate(max_items(100))]
    ignored_files: Vec<String>,
}

/// Start a backup. It's `pending` until Wings has archived the files.
#[utoipa::path(
    post,
    path = "/api/v1/servers/{server}/backups", operation_id = "createMyServerBackup",
    tag = "backups",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    request_body = NewBackup,
    responses(
        (status = 201, body = BackupResource),
        (status = 403),
        (status = 404),
        (status = 409, description = "The server is at its backup limit, or can't have backups"),
        (status = 422),
        (status = 429, description = "Too many backups started recently"),
        (status = 502)
    )
)]
pub async fn store(
    access: ClientServer,
    config: Section<Backups>,
    input: ValidRequest<NewBackup>,
) -> laravel::Result<(StatusCode, Json<BackupResource>)> {
    access.authorize(Permission::BackupCreate)?;
    let (input, request) = input.into_parts();
    let Started { backup, rotated } = backups::start(
        &config,
        &access.node,
        &access.server,
        backups::NewBackup {
            name: input.name,
            is_locked: input.is_locked,
            ignored_files: input.ignored_files,
        },
        false,
    )
    .await?;
    debug_assert!(rotated.is_empty());

    access
        .activity("server:backup.start", &request)
        .subject(&backup)
        .property("name", &backup.name)
        .property("locked", backup.is_locked)
        .log()
        .await?;

    Ok((StatusCode::CREATED, Json(BackupResource::from(&backup))))
}

/// One backup.
#[utoipa::path(
    get,
    path = "/api/v1/servers/{server}/backups/{backup}", operation_id = "getMyServerBackup",
    tag = "backups",
    params(
        ("server" = String, Path, description = "The server's UUID or short id"),
        ("backup" = String, Path, description = "The backup's UUID"),
    ),
    responses((status = 200, body = BackupResource), (status = 403), (status = 404), (status = 409))
)]
pub async fn show(access: ClientServer, Params(params): Params<BackupParams>) -> laravel::Result<Json<BackupResource>> {
    access.authorize(Permission::BackupRead)?;
    let backup = find(&access, &params).await?;

    Ok(Json(BackupResource::from(&backup)))
}

/// Delete a backup and its archive. Locked backups have to be unlocked first.
#[utoipa::path(
    delete,
    path = "/api/v1/servers/{server}/backups/{backup}", operation_id = "deleteMyServerBackup",
    tag = "backups",
    params(
        ("server" = String, Path, description = "The server's UUID or short id"),
        ("backup" = String, Path, description = "The backup's UUID"),
    ),
    responses(
        (status = 204),
        (status = 403),
        (status = 404),
        (status = 409, description = "The backup is locked"),
        (status = 502)
    )
)]
pub async fn destroy(
    access: ClientServer,
    config: Section<Backups>,
    Params(params): Params<BackupParams>,
    request: Request,
) -> laravel::Result<NoContent> {
    access.authorize(Permission::BackupDelete)?;
    let backup = find(&access, &params).await?;
    // A failed backup is never locked by Wings' report, so only a usable one is protected.
    if backup.is_locked && backup.is_complete() {
        return Err(laravel::abort_with(
            409,
            "This backup is locked. Unlock it to delete it.",
        ));
    }

    let (name, failed) = (backup.name.clone(), backup.is_failed());
    backups::delete(&config, &access.node, &access.server, backup).await?;

    access
        .activity("server:backup.delete", &request)
        .property("name", name)
        .property("failed", failed)
        .log()
        .await?;

    Ok(NoContent)
}

#[derive(Deserialize)]
pub struct BackupParams {
    backup: String,
}

/// The server's backup the route names.
async fn find(access: &ServerAccess, params: &BackupParams) -> laravel::Result<Backup> {
    let uuid = params.backup.parse::<Uuid>().map_err(|_| laravel::abort(404))?;

    Backup::first_where(Backup::server_id.eq(access.server.id) & Backup::uuid.eq(uuid))
        .await?
        .ok_or_else(|| laravel::abort(404))
}
