use laravel::auth::Authenticated;
use laravel::http::NoContent;
use laravel::prelude::*;

use crate::http::fractal::errors::api_error;
use crate::http::guards::ApplicationCaller;
use crate::models::{Access, Resource, Server, ServerTransfer};
use crate::servers;

/// Suspend a server. One already suspended is left as it is.
pub async fn store(
    Authenticated(caller): Authenticated<ApplicationCaller>,
    server: Server,
) -> laravel::Result<NoContent> {
    caller.authorize(Resource::Servers, Access::Write)?;
    toggle(server, true).await
}

/// Unsuspend a server.
pub async fn destroy(
    Authenticated(caller): Authenticated<ApplicationCaller>,
    server: Server,
) -> laravel::Result<NoContent> {
    caller.authorize(Resource::Servers, Access::Write)?;
    toggle(server, false).await
}

async fn toggle(server: Server, suspended: bool) -> laravel::Result<NoContent> {
    if server.is_suspended() == suspended {
        return Ok(NoContent);
    }
    if ServerTransfer::active(server.id).await?.is_some() {
        return Err(api_error(
            "ConflictHttpException",
            StatusCode::CONFLICT,
            "Cannot toggle suspension status on a server that is currently being transferred.",
        ));
    }
    servers::set_suspended(server, suspended).await?;

    Ok(NoContent)
}
