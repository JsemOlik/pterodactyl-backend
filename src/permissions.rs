//! What a user may do on a server. The keys match the PHP panel's and Wings', which checks the websocket ones.

use laravel::prelude::*;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Enum, ToSchema)]
pub enum Permission {
    #[serde(rename = "websocket.connect")]
    WebsocketConnect,
    #[serde(rename = "control.console")]
    ControlConsole,
    #[serde(rename = "control.start")]
    ControlStart,
    #[serde(rename = "control.stop")]
    ControlStop,
    #[serde(rename = "control.restart")]
    ControlRestart,
    #[serde(rename = "user.create")]
    UserCreate,
    #[serde(rename = "user.read")]
    UserRead,
    #[serde(rename = "user.update")]
    UserUpdate,
    #[serde(rename = "user.delete")]
    UserDelete,
    #[serde(rename = "file.create")]
    FileCreate,
    #[serde(rename = "file.read")]
    FileRead,
    #[serde(rename = "file.read-content")]
    FileReadContent,
    #[serde(rename = "file.update")]
    FileUpdate,
    #[serde(rename = "file.delete")]
    FileDelete,
    #[serde(rename = "file.archive")]
    FileArchive,
    #[serde(rename = "file.sftp")]
    FileSftp,
    #[serde(rename = "backup.create")]
    BackupCreate,
    #[serde(rename = "backup.read")]
    BackupRead,
    #[serde(rename = "backup.delete")]
    BackupDelete,
    #[serde(rename = "backup.download")]
    BackupDownload,
    #[serde(rename = "backup.restore")]
    BackupRestore,
    #[serde(rename = "allocation.read")]
    AllocationRead,
    #[serde(rename = "allocation.create")]
    AllocationCreate,
    #[serde(rename = "allocation.update")]
    AllocationUpdate,
    #[serde(rename = "allocation.delete")]
    AllocationDelete,
    #[serde(rename = "startup.read")]
    StartupRead,
    #[serde(rename = "startup.update")]
    StartupUpdate,
    #[serde(rename = "startup.docker-image")]
    StartupDockerImage,
    #[serde(rename = "database.create")]
    DatabaseCreate,
    #[serde(rename = "database.read")]
    DatabaseRead,
    #[serde(rename = "database.update")]
    DatabaseUpdate,
    #[serde(rename = "database.delete")]
    DatabaseDelete,
    #[serde(rename = "database.view_password")]
    DatabaseViewPassword,
    #[serde(rename = "schedule.create")]
    ScheduleCreate,
    #[serde(rename = "schedule.read")]
    ScheduleRead,
    #[serde(rename = "schedule.update")]
    ScheduleUpdate,
    #[serde(rename = "schedule.delete")]
    ScheduleDelete,
    #[serde(rename = "settings.rename")]
    SettingsRename,
    #[serde(rename = "settings.reinstall")]
    SettingsReinstall,
    #[serde(rename = "activity.read")]
    ActivityRead,
}

/// Every permission, for owners and root admins.
pub const ALL: &str = "*";

/// What root admins also see on the websocket: daemon errors, install output, and transfer progress.
pub const ADMIN_WEBSOCKET: [&str; 3] = [
    "admin.websocket.errors",
    "admin.websocket.install",
    "admin.websocket.transfer",
];

impl Permission {
    pub fn key(self) -> String {
        serde_json::to_value(self)
            .ok()
            .and_then(|value| value.as_str().map(ToOwned::to_owned))
            .unwrap_or_default()
    }
}
