use laravel::auth::RequestGuard;
use laravel::prelude::*;

use crate::http::guards::{ApplicationKeys, DeployKeys};
use crate::models::{Access, Configuration, Node, Resource};

/// The node's configuration as JSON, for `wings configure --panel-url … --token <key> --node <id>`. It takes the
/// node's deploy key, or an application key that may read nodes, as the old panel did.
pub async fn show(node: Node, request: Request) -> laravel::Result<Json<Configuration>> {
    if request.bearer_token().is_some_and(|token| token.starts_with("ptdk_")) {
        let caller = DeployKeys.user(&request).await?;
        if caller.is_none_or(|caller| caller.id != node.id) {
            return Err(laravel::abort_with(403, "This deploy key is for another node."));
        }
    } else {
        let Some(caller) = ApplicationKeys.user(&request).await? else {
            return Err(laravel::abort_with(401, "Unauthenticated."));
        };
        caller.authorize(Resource::Nodes, Access::Read)?;
    }

    Ok(Json(node.configuration(&laravel::config().app.url).await?))
}
