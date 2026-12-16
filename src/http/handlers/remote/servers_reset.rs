use laravel::http::NoContent;
use laravel::prelude::*;

use crate::models::{Node, Server, ServerStatus};

/// Wings calls this once it has booted, with a `null` body. Installs and restores it was running when it stopped
/// won't report back, so they're marked as finished.
pub async fn store(Authenticated(node): Authenticated<Node>) -> laravel::Result<NoContent> {
    Server::query()
        .filter(
            Server::node_id.eq(node.id)
                & Server::status.is_in([ServerStatus::Installing, ServerStatus::RestoringBackup]),
        )
        .update()
        .status(None::<ServerStatus>)
        .await?;

    Ok(NoContent)
}
