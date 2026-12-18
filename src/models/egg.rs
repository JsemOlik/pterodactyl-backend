use laravel::db::Json;
use laravel::model::{BelongsToMany, Faker, HasMany, IntoCreate, create, factory, model};
use laravel::prelude::*;
use laravel::str::Uuid;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::models::{EggVariable, Mount, Tag};

/// What an egg runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum EggKind {
    Game,
    Database,
}

/// One of the game icons the panel ships, shown for an egg's servers that have no icon of their own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum EggIcon {
    Minecraft,
    Cs2,
    Rust,
    Ark,
    Gmod,
    Insurgency,
    Tf2,
    Teamspeak,
    Mumble,
}

/// A Docker image a server may run, with the label shown in the image picker.
#[laravel::input]
#[derive(Clone, Debug, PartialEq, Serialize, ToSchema)]
pub struct DockerImage {
    #[validate(required, max_length(191))]
    pub name: String,
    #[validate(required, max_length(191), regex(r"\A[\w.\-/:@]+\z"))]
    pub image: String,
}

/// A template for a kind of server: how to install it, start it, stop it, and configure it.
#[model]
pub struct Egg {
    pub id: u64,
    pub uuid: Uuid,
    #[default]
    pub kind: EggKind,
    pub author: String,
    pub name: String,
    pub description: Option<String>,
    pub icon: Option<EggIcon>,
    pub features: Json<Vec<String>>,
    pub docker_images: Json<Vec<DockerImage>>,
    pub file_denylist: Json<Vec<String>>,
    pub update_url: Option<String>,
    pub startup: String,
    pub config_files: serde_json::Value,
    pub config_startup: serde_json::Value,
    pub config_logs: serde_json::Value,
    pub config_stop: Option<String>,
    pub script_install: Option<String>,
    #[default]
    pub script_entry: String,
    #[default]
    pub script_container: String,
    #[default]
    pub script_is_privileged: bool,
    #[default]
    pub force_outgoing_ip: bool,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    #[has_many]
    pub variables: HasMany<EggVariable>,
    #[belongs_to_many]
    pub tags: BelongsToMany<Tag>,
    #[belongs_to_many]
    pub mounts: BelongsToMany<Mount>,
}

pub const POSTGRES_FEATURE: &str = "managed_postgres";

impl Egg {
    pub fn managed_postgres(&self) -> bool {
        self.kind == EggKind::Database && self.features.iter().any(|f| f == POSTGRES_FEATURE)
    }

    pub fn reports_players(&self) -> bool {
        self.kind == EggKind::Game && self.features.iter().any(|f| f == "eula")
    }
}

#[factory(Egg)]
pub struct EggFactory;

impl EggFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<Egg> {
        let docker_images = Json(vec![DockerImage {
            name: "Java 21".into(),
            image: "ghcr.io/pterodactyl/yolks:java_21".into(),
        }]);

        create!(Egg {
            uuid: laravel::str::uuid(),
            author: "support@example.com",
            name: fake.unique().word(),
            features: Json(Vec::<String>::new()),
            docker_images,
            file_denylist: Json(Vec::<String>::new()),
            startup: "java -jar server.jar",
            config_files: serde_json::json!({}),
            config_startup: serde_json::json!({ "done": "Done" }),
            config_logs: serde_json::json!({}),
            config_stop: Some("stop".to_owned()),
        })
    }
}
