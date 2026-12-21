use laravel::model::model;
use laravel::time::Timestamp;

use crate::addons::{AddonFolder, AddonProvider};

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
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}
