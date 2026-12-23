//! Workload support is independent of the permissions a user was granted.
use serde::Serialize;
use utoipa::ToSchema;

use crate::models::{Egg, EggIcon, EggKind, Server};
use crate::permissions::Permission;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Capability {
    Console,
    Files,
    Sftp,
    Players,
    Startup,
    Databases,
    Users,
    Backups,
    Schedules,
    Network,
    Activity,
    Settings,
    ConnectionInfo,
    /// The plugin and mod browser.
    Addons,
    /// Minecraft worlds.
    Worlds,
    /// The panel can explain why it crashed.
    Crashes,
    /// The panel can measure how well the game keeps up.
    Performance,
}

#[derive(Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DatabaseEngine {
    Postgresql,
    Mariadb,
    Redis,
}

/// Contract between the panel and an egg that applies a generated login on boot.
pub struct ManagedDatabase {
    pub engine: DatabaseEngine,
    pub feature: &'static str,
    pub icon: EggIcon,
    pub username: &'static str,
    pub database: &'static str,
    pub password_env: &'static str,
}

/// Turns the plugin and mod browser on for an egg without the `eula` feature, like a Velocity or BungeeCord proxy.
const ADDONS_FEATURE: &str = "minecraft_addons";

const ENGINES: &[ManagedDatabase] = &[
    ManagedDatabase {
        engine: DatabaseEngine::Postgresql,
        feature: "managed_postgres",
        icon: EggIcon::Postgresql,
        username: "app",
        database: "app",
        password_env: "P_DATABASE_PASSWORD",
    },
    ManagedDatabase {
        engine: DatabaseEngine::Mariadb,
        feature: "managed_mariadb",
        icon: EggIcon::Mariadb,
        username: "app",
        database: "app",
        password_env: "P_DATABASE_PASSWORD",
    },
    ManagedDatabase {
        engine: DatabaseEngine::Redis,
        feature: "managed_redis",
        icon: EggIcon::Redis,
        username: "default",
        database: "0",
        password_env: "P_DATABASE_PASSWORD",
    },
];

pub fn managed_engine(features: &[String]) -> Option<&'static ManagedDatabase> {
    let mut matched = ENGINES
        .iter()
        .filter(|engine| features.iter().any(|f| f == engine.feature));
    let engine = matched.next()?;
    // Never pass a credential to an ambiguous template.
    matched.next().is_none().then_some(engine)
}

impl Egg {
    pub fn engine(&self) -> Option<&'static ManagedDatabase> {
        match self.kind {
            EggKind::Game => None,
            EggKind::Database => managed_engine(&self.features),
        }
    }

    pub fn display_icon(&self) -> Option<EggIcon> {
        self.icon.or_else(|| self.engine().map(|engine| engine.icon))
    }

    pub(crate) fn capabilities(&self) -> Vec<Capability> {
        use Capability::*;
        let mut caps = vec![Users, Backups, Schedules, Network, Activity, Settings];
        match self.kind {
            EggKind::Game => {
                caps.extend([Console, Files, Sftp, Startup, Databases]);
                if self.features.iter().any(|f| f == "eula") {
                    caps.extend([Players, Addons, Worlds, Crashes, Performance]);
                } else if self.features.iter().any(|f| f == ADDONS_FEATURE) {
                    caps.push(Addons);
                }
            }
            EggKind::Database => {}
        }
        caps
    }
}

impl Server {
    /// Requires the egg relationship to be loaded.
    pub fn capabilities(&self) -> Vec<Capability> {
        let mut caps = self.egg.capabilities();
        if self.egg.engine().is_some() && self.database_password.is_some() {
            caps.push(Capability::ConnectionInfo);
        }
        caps
    }
}

impl Permission {
    pub fn capability(self) -> Option<Capability> {
        use Permission::*;
        Some(match self {
            WebsocketConnect | ControlStart | ControlStop | ControlRestart => return None,
            ControlConsole => Capability::Console,
            UserCreate | UserRead | UserUpdate | UserDelete => Capability::Users,
            FileCreate | FileRead | FileReadContent | FileUpdate | FileDelete | FileArchive => Capability::Files,
            FileSftp => Capability::Sftp,
            BackupCreate | BackupRead | BackupDelete | BackupDownload | BackupRestore => Capability::Backups,
            AllocationRead | AllocationCreate | AllocationUpdate | AllocationDelete => Capability::Network,
            StartupRead | StartupUpdate | StartupDockerImage => Capability::Startup,
            DatabaseCreate | DatabaseRead | DatabaseUpdate | DatabaseDelete | DatabaseViewPassword => {
                Capability::Databases
            }
            ScheduleCreate | ScheduleRead | ScheduleUpdate | ScheduleDelete => Capability::Schedules,
            SettingsRename | SettingsReinstall => Capability::Settings,
            ActivityRead => Capability::Activity,
        })
    }
}
