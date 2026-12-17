//! Work that runs on the queue.

use laravel::queue::{Queueable, job};
use laravel::str::Uuid;

use crate::models::{Node, Server};
use crate::wings;

/// Has Wings drop a user's open websockets and SFTP sessions on a server, after their access to it changed.
/// Retries for a while in case the node is briefly unreachable.
#[derive(Queueable)]
pub struct RevokeServerAccess {
    pub user: Uuid,
    pub server_id: u64,
}

#[job(tries = 3, backoff = [10.seconds(), 30.seconds()])]
impl RevokeServerAccess {
    async fn handle(self) -> laravel::Result<()> {
        // A server deleted in the meantime has nothing left to revoke.
        let Some(server) = Server::find(self.server_id).await? else {
            return Ok(());
        };
        let node = Node::find_or_fail(server.node_id).await?;

        wings::deauthorize_user(&node, self.user, &[server.uuid]).await?;

        Ok(())
    }
}
