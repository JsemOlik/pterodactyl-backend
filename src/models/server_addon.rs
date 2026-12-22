use laravel::db::Json;
use laravel::model::model;
use laravel::time::Timestamp;

use crate::addons::{AddonFolder, AddonLoader, AddonProvider};

/// A plugin or mod the panel put on a server. The file is what counts: a row whose file is gone is ignored.
#[model]
pub struct ServerAddon {
    pub id: u64,
    pub server_id: u64,
    pub provider: AddonProvider,
    pub project_id: String,
    pub version_id: String,
    pub version_name: String,
    pub name: String,
    pub icon_url: Option<String>,
    pub page_url: String,
    pub folder: AddonFolder,
    pub file: String,
    /// What it was installed for, or last checked for.
    pub loader: Option<AddonLoader>,
    pub game_version: Option<String>,
    /// The newer version the last check found.
    pub latest_version_id: Option<String>,
    pub latest_version_name: Option<String>,
    /// Names of what that version needs and the installed one didn't.
    pub latest_needs: Option<Json<Vec<String>>>,
    pub checked_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}
