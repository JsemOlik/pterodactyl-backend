use laravel::db::Json;
use laravel::model::model;
use laravel::str::Uuid;
use laravel::time::Timestamp;

use crate::addons::AddonLoader;
use crate::modpacks::script::Keep;
use crate::modpacks::{MissingMod, ModpackProvider};

/// The modpack a server runs. Reinstalling the server installs it again, instead of running the egg's script.
#[model]
pub struct ServerModpack {
    pub id: u64,
    pub server_id: u64,
    pub install_id: Uuid,
    pub provider: ModpackProvider,
    pub project_id: String,
    pub version_id: String,
    pub version_name: String,
    pub name: String,
    pub icon_url: Option<String>,
    pub page_url: String,
    pub game_version: String,
    pub loader: AddonLoader,
    pub loader_version: String,
    pub missing: Json<Vec<MissingMod>>,
    pub container: String,
    #[serde(skip)]
    pub script: String,
    /// What the next run of the script leaves alone.
    pub keep: Keep,
    pub previous_startup: String,
    pub previous_image: String,
    /// The newer version the last check found.
    pub latest_version_id: Option<String>,
    pub latest_version_name: Option<String>,
    pub checked_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}
