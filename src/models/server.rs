use laravel::model::{BelongsTo, BelongsToMany, Faker, HasMany, IntoCreate, create, factory, model, update};
use laravel::prelude::*;
use laravel::str::Uuid;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::models::{Allocation, Backup, Database, Egg, Mount, Node, Schedule, ServerVariable, Subuser, User};

/// Why a server isn't running normally. A server with no status is installed and usable.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ServerStatus {
    Installing,
    InstallFailed,
    ReinstallFailed,
    Suspended,
    RestoringBackup,
}

/// A game server (or other workload) running on a node.
#[model]
pub struct Server {
    pub id: u64,
    pub uuid: Uuid,
    pub short_id: String,
    pub external_id: Option<String>,
    pub node_id: u64,
    pub owner_id: u64,
    pub egg_id: u64,
    pub allocation_id: u64,
    pub name: String,
    #[default]
    pub description: String,
    /// The icon's file name under [`ICON_DIRECTORY`](crate::servers::ICON_DIRECTORY), like `<sha256 prefix>.png`.
    pub icon: Option<String>,
    #[serde(skip)]
    pub database_password: Option<laravel::crypt::Encrypted<String>>,
    pub status: Option<ServerStatus>,
    #[default]
    pub skip_scripts: bool,
    pub memory: u64,
    #[default]
    pub swap: i64,
    pub disk: u64,
    #[default]
    pub io: i32,
    #[default]
    pub cpu: i32,
    pub threads: Option<String>,
    #[default]
    pub oom_disabled: bool,
    pub startup: String,
    pub image: String,
    #[default]
    pub allocation_limit: i32,
    #[default]
    pub database_limit: i32,
    #[default]
    pub backup_limit: i32,
    /// Whether the panel measures the TPS every few minutes, by typing a command into the console.
    #[default]
    pub record_tps: bool,
    pub installed_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    #[belongs_to]
    pub node: BelongsTo<Node>,
    #[belongs_to]
    pub owner: BelongsTo<User>,
    #[belongs_to]
    pub egg: BelongsTo<Egg>,
    /// The primary allocation: the IP and port players connect to.
    #[belongs_to]
    pub allocation: BelongsTo<Allocation>,
    /// Every allocation the server uses, the primary one included.
    #[has_many]
    pub allocations: HasMany<Allocation>,
    #[has_many]
    pub variables: HasMany<ServerVariable>,
    #[has_many]
    pub subusers: HasMany<Subuser>,
    #[has_many]
    pub backups: HasMany<Backup>,
    #[has_many]
    pub databases: HasMany<Database>,
    #[has_many]
    pub schedules: HasMany<Schedule>,
    #[belongs_to_many]
    pub mounts: BelongsToMany<Mount>,
}

impl Server {
    /// A new version 4 UUID and its short id, as Wings requires.
    pub fn new_identity() -> (Uuid, String) {
        let uuid = laravel::str::uuid();
        let short_id = uuid.to_string()[..8].to_owned();
        (uuid, short_id)
    }

    pub fn is_suspended(&self) -> bool {
        self.status == Some(ServerStatus::Suspended)
    }

    pub fn is_installed(&self) -> bool {
        self.installed_at.is_some()
    }

    /// Runs the egg's install script again, keeping the server's files. When Wings can't be reached, the status is
    /// put back and nothing changes.
    pub async fn reinstall(&mut self, node: &Node) -> laravel::Result<()> {
        let previous = self.status;
        update!(self {
            status: Some(ServerStatus::Installing)
        })
        .await?;

        if let Err(error) = crate::wings::reinstall_server(node, self).await {
            tracing::warn!(server = self.id, %error, "Wings couldn't reinstall the server");
            update!(self { status: previous }).await?;
            return Err(laravel::abort_with(
                502,
                format!("Couldn't reach Wings on {}, so nothing changed.", node.name),
            ));
        }

        Ok(())
    }
}

#[factory(Server)]
pub struct ServerFactory;

impl ServerFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<Server> {
        let (uuid, short_id) = Server::new_identity();
        create!(Server {
            uuid,
            short_id,
            node: Node::factory(),
            owner: User::factory(),
            egg: Egg::factory(),
            allocation: Allocation::factory(),
            name: fake.words(2),
            memory: 1024u64,
            disk: 5120u64,
            io: 500,
            oom_disabled: true,
            startup: "java -Xmx{{SERVER_MEMORY}}M -jar server.jar",
            image: "ghcr.io/pterodactyl/yolks:java_21",
            installed_at: Some(Timestamp::now()),
        })
    }
}
