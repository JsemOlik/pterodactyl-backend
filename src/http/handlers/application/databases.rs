use laravel::auth::Authenticated;
use laravel::config::Section;
use laravel::db;
use laravel::http::NoContent;
use laravel::prelude::*;
use laravel::validation::{ValidatesRequest, invalid};
use serde_json::Value;

use super::users::ShowQuery;
use crate::config::databases::Databases;
use crate::databases;
use crate::http::fractal::errors::api_error;
use crate::http::fractal::{Fractal, created, list, may_write, transformers};
use crate::http::guards::ApplicationCaller;
use crate::models::{Access, Database, DatabaseHost, Resource, Server};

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
    let database = find(server, database).await?;

    let fractal = Fractal::new(caller, query.include.as_deref());
    let mut rendered = transformers::databases(&fractal, "", vec![database], "server_database").await?;
    Ok(Json(rendered.remove(0)))
}

#[laravel::input]
pub struct StoreDatabase {
    /// The name, which the panel prefixes with the server's, like `s1_`.
    #[validate(required, max_length(48), regex(r"\A[A-Za-z0-9_-]+\z"))]
    database: String,
    /// Where the database's user may connect from, like `%` or `10.0.0.%`.
    #[validate(required, regex(r"\A[0-9%.]{1,15}\z"))]
    remote: String,
    #[validate(required, exists(DatabaseHost::id))]
    host: u64,
}

impl ValidatesRequest for StoreDatabase {
    async fn authorize(request: &Request) -> laravel::Result<bool> {
        may_write(request, Resource::ServerDatabases).await
    }
}

/// Make a database and its user for the server on a host.
pub async fn store(
    Authenticated(caller): Authenticated<ApplicationCaller>,
    config: Section<Databases>,
    server: Server,
    Query(query): Query<ShowQuery>,
    Valid(input): Valid<StoreDatabase>,
) -> laravel::Result<(StatusCode, Json<Value>)> {
    if !config.enabled {
        return Err(api_error(
            "DatabaseClientFeatureNotEnabledException",
            StatusCode::BAD_REQUEST,
            "Client database feature is not enabled for this Panel.",
        ));
    }
    let name = databases::database_name(&server, &input.database);
    let taken = Database::query()
        .filter(Database::server_id.eq(server.id) & Database::database.eq(&name))
        .exists()
        .await?;
    if taken {
        invalid!(database => "The database has already been taken.");
    }
    let host = DatabaseHost::find_or_fail(input.host).await?;

    let database = db::transaction(async |_| {
        // One request at a time per server, so two can't both take the last place.
        Server::query()
            .filter(Server::id.eq(server.id))
            .lock_for_update()
            .first()
            .await?;
        let count = Database::query()
            .filter(Database::server_id.eq(server.id))
            .count()
            .await?;
        if count >= u64::try_from(server.database_limit).unwrap_or(0) {
            return Err(api_error(
                "TooManyDatabasesException",
                StatusCode::BAD_REQUEST,
                "Operation aborted: creating a new database would put this server over the defined limit.",
            ));
        }
        let (database, _) = databases::create(&server, &host, name.clone(), input.remote.clone())
            .await
            .map_err(host_failed(&host))?;

        Ok(database)
    })
    .await?;

    let path = format!("servers/{}/databases/{}", server.id, database.id);
    let fractal = Fractal::new(caller, query.include.as_deref());
    let mut rendered = transformers::databases(&fractal, "", vec![database], "server_database").await?;
    Ok(created(rendered.remove(0), &path))
}

/// Drop a database and its user from their host.
pub async fn destroy(
    Authenticated(caller): Authenticated<ApplicationCaller>,
    Params((server, database)): Params<(u64, u64)>,
) -> laravel::Result<NoContent> {
    caller.authorize(Resource::ServerDatabases, Access::Write)?;
    let database = find(server, database).await?;
    let host = DatabaseHost::find_or_fail(database.database_host_id).await?;
    databases::delete(database).await.map_err(host_failed(&host))?;

    Ok(NoContent)
}

/// The server's database, or a 404.
pub async fn find(server: u64, database: u64) -> laravel::Result<Database> {
    Database::query()
        .filter(Database::id.eq(database) & Database::server_id.eq(server))
        .first_or_fail()
        .await
}

/// A host that couldn't do what was asked is a server error here, as it was in the old panel.
pub fn host_failed(host: &DatabaseHost) -> impl FnOnce(laravel::Error) -> laravel::Error + '_ {
    move |error| {
        let error = databases::error(host, error);
        laravel::abort_with(500, error.to_string())
    }
}
