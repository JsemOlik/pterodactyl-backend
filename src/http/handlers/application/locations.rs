use laravel::auth::Authenticated;
use laravel::prelude::*;
use serde_json::Value;

use super::users::ShowQuery;
use crate::http::fractal::{Fractal, page, per_page, single, transformers};
use crate::http::guards::ApplicationCaller;
use crate::models::{Access, Location, Resource};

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
