use laravel::auth::Authenticated;
use laravel::prelude::*;
use laravel::str::Uuid;
use serde_json::Value;

use super::users::ShowQuery;
use crate::http::fractal::{Fractal, page, per_page, single, transformers};
use crate::http::guards::ApplicationCaller;
use crate::models::{Access, Resource, Server};

#[laravel::input]
#[derive(Default)]
pub struct ServerFilter {
    uuid: Option<String>,
    #[serde(rename = "uuidShort")]
    uuid_short: Option<String>,
    name: Option<String>,
    description: Option<String>,
    image: Option<String>,
    external_id: Option<String>,
}

#[laravel::query]
pub struct ServerQuery {
    include: Option<String>,
    /// Matches the UUID, short ID, name, description or external ID.
    search: Option<String>,
    filter: Option<ServerFilter>,
    #[validate(one_of("id", "-id", "uuid", "-uuid"))]
    sort: Option<String>,
    per_page: Option<String>,
}

pub async fn index(
    Authenticated(caller): Authenticated<ApplicationCaller>,
    Query(query): Query<ServerQuery>,
) -> laravel::Result<Json<Value>> {
    caller.authorize(Resource::Servers, Access::Read)?;
    let filter = query.filter.unwrap_or_default();
    let search = query
        .search
        .as_deref()
        .map(str::trim)
        .filter(|search| !search.is_empty());

    let servers = Server::query()
        .when_some(search, |query, search| {
            let by_uuid = search
                .parse::<Uuid>()
                .map_or_else(|_| Server::id.eq(0), |uuid| Server::uuid.eq(uuid));
            query.filter(
                by_uuid
                    | Server::short_id.contains(search)
                    | Server::name.contains(search)
                    | Server::description.contains(search)
                    | Server::external_id.contains(search),
            )
        })
        .when_some(filter.uuid.as_deref(), |query, uuid| {
            match uuid.trim().parse::<Uuid>() {
                Ok(uuid) => query.filter(Server::uuid.eq(uuid)),
                Err(_) => query.filter(Server::id.eq(0)),
            }
        })
        .when_some(filter.uuid_short.as_deref(), |query, short| {
            query.filter(Server::short_id.contains(short))
        })
        .when_some(filter.name.as_deref(), |query, name| {
            query.filter(Server::name.contains(name))
        })
        .when_some(filter.description.as_deref(), |query, description| {
            query.filter(Server::description.contains(description))
        })
        .when_some(filter.image.as_deref(), |query, image| {
            query.filter(Server::image.contains(image))
        })
        .when_some(filter.external_id.as_deref(), |query, external_id| {
            query.filter(Server::external_id.contains(external_id))
        })
        .order_by(match query.sort.as_deref() {
            Some("-id") => Server::id.desc(),
            Some("uuid") => Server::uuid.asc(),
            Some("-uuid") => Server::uuid.desc(),
            _ => Server::id.asc(),
        })
        .paginate(per_page(query.per_page.as_deref())?)
        .await?;

    let fractal = Fractal::new(caller, query.include.as_deref());
    let items = transformers::servers(&fractal, "", servers.items().to_vec()).await?;
    Ok(Json(page(&servers, items)))
}

pub async fn show(
    Authenticated(caller): Authenticated<ApplicationCaller>,
    server: Server,
    Query(query): Query<ShowQuery>,
) -> laravel::Result<Json<Value>> {
    caller.authorize(Resource::Servers, Access::Read)?;
    render(caller, server, query.include.as_deref()).await
}

pub async fn render(caller: ApplicationCaller, server: Server, include: Option<&str>) -> laravel::Result<Json<Value>> {
    let fractal = Fractal::new(caller, include);
    let mut rendered = transformers::servers(&fractal, "", vec![server]).await?;
    Ok(single(rendered.remove(0)))
}

/// The same, without the `extensions` a view adds, as the old panel's lookups by external ID returned it.
pub async fn render_external(
    caller: ApplicationCaller,
    server: Server,
    include: Option<&str>,
) -> laravel::Result<Json<Value>> {
    let fractal = Fractal::new(caller, include);
    let mut rendered = transformers::servers(&fractal, "", vec![server]).await?;
    Ok(Json(rendered.remove(0)))
}
