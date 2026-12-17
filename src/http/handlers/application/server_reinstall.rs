use laravel::auth::Authenticated;
use laravel::http::NoContent;
use laravel::prelude::*;

use crate::activity::Activity;
use crate::http::guards::ApplicationCaller;
use crate::models::{Access, Node, Resource, Server, ServerStatus};

/// Run the egg's install script again.
pub async fn store(
    Authenticated(caller): Authenticated<ApplicationCaller>,
    mut server: Server,
    request: Request,
) -> laravel::Result<NoContent> {
    caller.authorize(Resource::Servers, Access::Write)?;
    let failed = matches!(
        server.status,
        Some(ServerStatus::Installing | ServerStatus::InstallFailed | ServerStatus::ReinstallFailed)
    );
    if server.skip_scripts && !failed {
        return Err(laravel::abort_with(
            400,
            "This server is configured to skip its egg's install script. Reinstalling is not available until that setting is disabled.",
        ));
    }

    let node = Node::find_or_fail(server.node_id).await?;
    server.reinstall(&node).await?;
    Activity::event("server:reinstall", &request)
        .actor(&caller.user)
        .subject(&server)
        .log()
        .await?;

    Ok(NoContent)
}
