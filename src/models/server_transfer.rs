use laravel::db::Json;
use laravel::model::{BelongsTo, model};
use laravel::time::Timestamp;

use crate::models::{Node, Server};

/// A server moving to another node. The old node's Wings sends the files to the new node's, which reports back.
/// While it's going, the server keeps its old node and primary allocation, and holds the new allocations too so
/// nobody takes them.
#[model]
pub struct ServerTransfer {
    pub id: u64,
    pub server_id: u64,
    pub old_node_id: u64,
    pub new_node_id: u64,
    pub old_allocation_id: u64,
    pub new_allocation_id: u64,
    #[default]
    pub old_additional_allocation_ids: Json<Vec<u64>>,
    #[default]
    pub new_additional_allocation_ids: Json<Vec<u64>>,
    /// Empty while the transfer is going.
    pub successful: Option<bool>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    #[belongs_to]
    pub server: BelongsTo<Server>,
    #[belongs_to(foreign_key = "old_node_id")]
    pub old_node: BelongsTo<Node>,
    #[belongs_to(foreign_key = "new_node_id")]
    pub new_node: BelongsTo<Node>,
}

impl ServerTransfer {
    /// The server's transfer that's still going, if it has one.
    pub async fn active(server_id: u64) -> laravel::Result<Option<Self>> {
        Self::query()
            .filter(Self::server_id.eq(server_id) & Self::successful.is_null())
            .order_by(Self::id.desc())
            .first()
            .await
    }

    /// The new primary allocation, then the additional ones.
    pub fn new_allocation_ids(&self) -> Vec<u64> {
        std::iter::once(self.new_allocation_id)
            .chain(self.new_additional_allocation_ids.0.iter().copied())
            .collect()
    }

    /// The old primary allocation, then the additional ones.
    pub fn old_allocation_ids(&self) -> Vec<u64> {
        std::iter::once(self.old_allocation_id)
            .chain(self.old_additional_allocation_ids.0.iter().copied())
            .collect()
    }
}
