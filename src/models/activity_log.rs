use std::net::IpAddr;

use laravel::model::{BelongsTo, HasMany, model};
use laravel::str::Uuid;
use laravel::time::Timestamp;

use crate::models::User;

/// Something a user, an API key, or the system did.
#[model]
pub struct ActivityLog {
    pub id: u64,
    pub batch: Option<Uuid>,
    pub event: String,
    pub ip: IpAddr,
    pub description: Option<String>,
    pub actor_id: Option<u64>,
    pub properties: serde_json::Value,
    pub created_at: Timestamp,

    #[belongs_to(foreign_key = "actor_id")]
    pub actor: BelongsTo<Option<User>>,
    #[has_many]
    pub subjects: HasMany<ActivityLogSubject>,
}

/// Links an activity entry to a record it is about, so each record can show its own feed.
#[model]
pub struct ActivityLogSubject {
    pub id: u64,
    pub activity_log_id: u64,
    pub subject_type: String,
    pub subject_id: u64,
}
