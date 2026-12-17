use laravel::http::NoContent;
use laravel::prelude::*;

use super::servers::find;
use crate::models::{Node, ServerTransfer};
use crate::transfers;

/// The node the server moved to has it, and says so. Only that node may.
pub async fn success(
    Authenticated(node): Authenticated<Node>,
    Params(uuid): Params<String>,
) -> laravel::Result<NoContent> {
    let transfer = active(&uuid).await?;
    if transfer.new_node_id != node.id {
        return Err(laravel::abort_with(
            403,
            "Only the node the server is moving to can say it arrived.",
        ));
    }
    transfers::complete(&transfer).await?;

    Ok(NoContent)
}

/// Either node says the transfer didn't work.
pub async fn failure(
    Authenticated(node): Authenticated<Node>,
    Params(uuid): Params<String>,
) -> laravel::Result<NoContent> {
    let transfer = active(&uuid).await?;
    if transfer.new_node_id != node.id && transfer.old_node_id != node.id {
        return Err(laravel::abort_with(403, "This node isn't part of the transfer."));
    }
    transfers::fail(&transfer).await?;

    Ok(NoContent)
}

async fn active(uuid: &str) -> laravel::Result<ServerTransfer> {
    let server = find(uuid).await?;
    ServerTransfer::active(server.id)
        .await?
        .ok_or_else(|| laravel::abort_with(409, "The server isn't being moved."))
}
