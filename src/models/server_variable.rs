use laravel::model::{BelongsTo, model};
use laravel::time::Timestamp;

use crate::models::{EggVariable, Server};

/// A server's value for one of its egg's variables.
#[model]
pub struct ServerVariable {
    pub id: u64,
    pub server_id: u64,
    pub variable_id: u64,
    #[default]
    pub value: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    #[belongs_to]
    pub server: BelongsTo<Server>,
    #[belongs_to]
    pub variable: BelongsTo<EggVariable>,
}
