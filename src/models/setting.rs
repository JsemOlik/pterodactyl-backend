use laravel::db::Json;
use laravel::model::model;
use laravel::time::Timestamp;

/// One group of panel settings, like `general` or `mail`. Read them through [`crate::settings::Settings`].
#[model]
pub struct Setting {
    pub id: u64,
    pub key: String,
    pub value: Json<serde_json::Value>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}
