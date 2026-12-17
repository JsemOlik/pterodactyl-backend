use laravel::auth::Authenticated;
use laravel::http::NoContent;
use laravel::prelude::*;

use super::databases::{find, host_failed};
use crate::databases;
use crate::http::guards::ApplicationCaller;
use crate::models::{Access, DatabaseHost, Resource};

/// Give a database's user a new password.
pub async fn store(
    Authenticated(caller): Authenticated<ApplicationCaller>,
    Params((server, database)): Params<(u64, u64)>,
) -> laravel::Result<NoContent> {
    caller.authorize(Resource::ServerDatabases, Access::Write)?;
    let mut database = find(server, database).await?;
    let host = DatabaseHost::find_or_fail(database.database_host_id).await?;
    databases::rotate_password(&mut database)
        .await
        .map_err(host_failed(&host))?;

    Ok(NoContent)
}
