use laravel::db::Json;
use laravel::model::{BelongsTo, model};
use laravel::time::Timestamp;

use crate::models::User;
use crate::permissions::Permission;

/// Someone other than the owner who may use a server, with the permissions the owner gave them.
#[model]
pub struct Subuser {
    pub id: u64,
    pub user_id: u64,
    pub server_id: u64,
    pub permissions: Json<Vec<Permission>>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    #[belongs_to]
    pub user: BelongsTo<User>,
}
