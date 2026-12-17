use laravel::auth::Authenticated;
use laravel::prelude::*;
use serde_json::Value;

use super::users::ShowQuery;
use crate::http::fractal::{Fractal, list, transformers};
use crate::http::guards::ApplicationCaller;
use crate::models::{Access, Database, Resource, Server};

/// A server's databases, all of them: the old panel didn't paginate these.
pub async fn index(
    Authenticated(caller): Authenticated<ApplicationCaller>,
    server: Server,
    Query(query): Query<ShowQuery>,
) -> laravel::Result<Json<Value>> {
    caller.authorize(Resource::ServerDatabases, Access::Read)?;
    let databases = Database::query()
        .filter(Database::server_id.eq(server.id))
        .order_by(Database::id)
        .get()
        .await?;

    let fractal = Fractal::new(caller, query.include.as_deref());
    let items = transformers::databases(&fractal, "", databases, "server_database").await?;
    Ok(Json(list(items)))
}

pub async fn show(
    Authenticated(caller): Authenticated<ApplicationCaller>,
    Params((server, database)): Params<(u64, u64)>,
    Query(query): Query<ShowQuery>,
) -> laravel::Result<Json<Value>> {
    caller.authorize(Resource::ServerDatabases, Access::Read)?;
    let database = Database::query()
        .filter(Database::id.eq(database) & Database::server_id.eq(server))
        .first_or_fail()
        .await?;

    let fractal = Fractal::new(caller, query.include.as_deref());
    let mut rendered = transformers::databases(&fractal, "", vec![database], "server_database").await?;
    Ok(Json(rendered.remove(0)))
}
