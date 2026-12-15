use laravel::prelude::*;

use crate::models::{Configuration, Node};

/// The node's configuration as JSON, for `wings configure --panel-url … --token <deploy key> --node <id>`.
pub async fn show(Authenticated(caller): Authenticated<Node>, node: Node) -> laravel::Result<Json<Configuration>> {
    if caller.id != node.id {
        return Err(laravel::abort_with(403, "This deploy key is for another node."));
    }

    Ok(Json(node.configuration(&laravel::config().app.url).await?))
}
