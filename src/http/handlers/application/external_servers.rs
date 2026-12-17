use laravel::auth::Authenticated;
use laravel::prelude::*;
use serde_json::Value;

use super::servers::render_external;
use super::users::ShowQuery;
use crate::http::guards::ApplicationCaller;
use crate::models::{Access, Resource, Server};

/// A server by the ID another system knows it by.
pub async fn show(
    Authenticated(caller): Authenticated<ApplicationCaller>,
    Params(external_id): Params<String>,
    Query(query): Query<ShowQuery>,
) -> laravel::Result<Json<Value>> {
    caller.authorize(Resource::Servers, Access::Read)?;
    let server = Server::query()
        .filter(Server::external_id.eq(&external_id))
        .first_or_fail()
        .await?;

    render_external(caller, server, query.include.as_deref()).await
}
