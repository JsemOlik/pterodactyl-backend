use laravel::auth::Authenticated;
use laravel::http::NoContent;
use laravel::model::{create, update};
use laravel::prelude::*;
use laravel::validation::ValidatesRequest;
use serde_json::Value;

use super::users::ShowQuery;
use crate::http::fractal::errors::api_error;
use crate::http::fractal::{
    Fractal, created, extended, may_write, page, per_page, single, transformers, write_include,
};
use crate::http::guards::ApplicationCaller;
use crate::models::{Access, Location, Node, Resource};

#[laravel::input]
#[derive(Default)]
pub struct LocationFilter {
    short: Option<String>,
    long: Option<String>,
}

#[laravel::query]
pub struct LocationQuery {
    include: Option<String>,
    filter: Option<LocationFilter>,
    #[validate(one_of("id", "-id"))]
    sort: Option<String>,
    per_page: Option<String>,
}

pub async fn index(
    Authenticated(caller): Authenticated<ApplicationCaller>,
    Query(query): Query<LocationQuery>,
) -> laravel::Result<Json<Value>> {
    caller.authorize(Resource::Locations, Access::Read)?;
    let filter = query.filter.unwrap_or_default();

    let locations = Location::query()
        .when_some(filter.short.as_deref(), |query, short| {
            query.filter(Location::short.contains(short))
        })
        .when_some(filter.long.as_deref(), |query, long| {
            query.filter(Location::long.contains(long))
        })
        .order_by(if query.sort.as_deref() == Some("-id") {
            Location::id.desc()
        } else {
            Location::id.asc()
        })
        .paginate(per_page(query.per_page.as_deref())?)
        .await?;

    let fractal = Fractal::new(caller, query.include.as_deref());
    let items = transformers::locations(&fractal, "", locations.items().to_vec()).await?;
    Ok(Json(page(&locations, items)))
}

pub async fn show(
    Authenticated(caller): Authenticated<ApplicationCaller>,
    location: Location,
    Query(query): Query<ShowQuery>,
) -> laravel::Result<Json<Value>> {
    caller.authorize(Resource::Locations, Access::Read)?;
    let fractal = Fractal::new(caller, query.include.as_deref());
    let mut rendered = transformers::locations(&fractal, "", vec![location]).await?;
    Ok(single(rendered.remove(0)))
}

#[laravel::input(fills = Location)]
pub struct StoreLocation {
    #[validate(required, max_length(60), unique(Location::short))]
    short: String,
    #[validate(max_length(191))]
    long: Option<String>,
    #[fill(skip)]
    include: Option<String>,
}

impl ValidatesRequest for StoreLocation {
    async fn authorize(request: &Request) -> laravel::Result<bool> {
        may_write(request, Resource::Locations).await
    }
}

pub async fn store(
    Authenticated(caller): Authenticated<ApplicationCaller>,
    Query(query): Query<ShowQuery>,
    Valid(input): Valid<StoreLocation>,
) -> laravel::Result<(StatusCode, Json<Value>)> {
    let location = create!(Location { ..&input }).await?;

    let include = write_include(query.include.as_deref(), input.include.as_deref());
    let fractal = Fractal::new(caller, include);
    let mut rendered = transformers::locations(&fractal, "", vec![location.clone()]).await?;
    Ok(created(
        extended(rendered.remove(0)),
        &format!("locations/{}", location.id),
    ))
}

#[laravel::input(fills = Location)]
pub struct UpdateLocation {
    #[validate(required, max_length(60), unique(Location::short, ignore = route("location")))]
    short: String,
    #[validate(max_length(191))]
    long: Option<String>,
    #[fill(skip)]
    include: Option<String>,
}

impl ValidatesRequest for UpdateLocation {
    async fn authorize(request: &Request) -> laravel::Result<bool> {
        may_write(request, Resource::Locations).await
    }
}

pub async fn update(
    Authenticated(caller): Authenticated<ApplicationCaller>,
    mut location: Location,
    Query(query): Query<ShowQuery>,
    Valid(input): Valid<UpdateLocation>,
) -> laravel::Result<Json<Value>> {
    update!(location { ..&input }).await?;

    let include = write_include(query.include.as_deref(), input.include.as_deref());
    let fractal = Fractal::new(caller, include);
    let mut rendered = transformers::locations(&fractal, "", vec![location]).await?;
    Ok(single(rendered.remove(0)))
}

pub async fn destroy(
    Authenticated(caller): Authenticated<ApplicationCaller>,
    location: Location,
) -> laravel::Result<NoContent> {
    caller.authorize(Resource::Locations, Access::Write)?;
    if Node::query().filter(Node::location_id.eq(location.id)).exists().await? {
        return Err(api_error(
            "HasActiveNodesException",
            StatusCode::BAD_REQUEST,
            "Cannot delete a location that has active nodes attached to it.",
        ));
    }
    Location::query().filter(Location::id.eq(location.id)).delete().await?;

    Ok(NoContent)
}
