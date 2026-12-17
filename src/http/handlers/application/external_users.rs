use laravel::auth::Authenticated;
use laravel::prelude::*;
use serde_json::Value;

use super::users::{ShowQuery, render_external};
use crate::http::guards::ApplicationCaller;
use crate::models::{Access, Resource, User};

/// A user by the ID another system knows them by.
pub async fn show(
    Authenticated(caller): Authenticated<ApplicationCaller>,
    Params(external_id): Params<String>,
    Query(query): Query<ShowQuery>,
) -> laravel::Result<Json<Value>> {
    caller.authorize(Resource::Users, Access::Read)?;
    let user = User::query()
        .filter(User::external_id.eq(&external_id))
        .first_or_fail()
        .await?;

    render_external(caller, user, query.include.as_deref()).await
}
