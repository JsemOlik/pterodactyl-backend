use laravel::db::{self, Json};
use laravel::model::{BelongsTo, model};
use laravel::time::Timestamp;
use sha2::{Digest, Sha256};

use crate::models::User;
use crate::permissions::Permission;

/// A link that gives whoever opens it access to a server.
#[model]
pub struct ServerInvite {
    pub id: u64,
    pub server_id: u64,
    /// Whoever made it.
    pub user_id: u64,
    #[serde(skip)]
    pub token_hash: String,
    pub permissions: Json<Vec<Permission>>,
    pub max_uses: i32,
    #[default]
    pub uses: i32,
    pub expires_at: Timestamp,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    #[belongs_to]
    pub user: BelongsTo<User>,
}

impl ServerInvite {
    /// Whether it can still be used.
    pub fn is_open(&self) -> bool {
        self.uses < self.max_uses && self.expires_at > laravel::now().timestamp()
    }

    /// Deletes the links that stopped working. Called every hour by the scheduler.
    pub async fn prune() -> laravel::Result<()> {
        let now = laravel::now().timestamp();
        db::query!("DELETE FROM server_invites WHERE expires_at <= {now} OR uses >= max_uses")
            .delete()
            .await?;

        Ok(())
    }

    pub fn hash(token: &str) -> String {
        hex::encode(Sha256::digest(token))
    }
}
