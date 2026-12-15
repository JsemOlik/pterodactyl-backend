use laravel::http::NoContent;
use laravel::model::{create, update};
use laravel::pagination::Paginator;
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::Serialize;
use utoipa::ToSchema;

use crate::models::{Location, Node};
use crate::openapi::Page;

#[derive(Serialize, ToSchema)]
pub struct LocationResource {
    pub id: u64,
    pub short: String,
    pub long: Option<String>,
    pub nodes_count: u64,
    #[schema(value_type = String, format = DateTime)]
    pub created_at: Timestamp,
    #[schema(value_type = String, format = DateTime)]
    pub updated_at: Timestamp,
}

impl From<Location> for LocationResource {
    fn from(location: Location) -> Self {
        Self {
            id: location.id,
            nodes_count: location.nodes.count(),
            short: location.short,
            long: location.long,
            created_at: location.created_at,
            updated_at: location.updated_at,
        }
    }
}

#[laravel::query]
pub struct LocationFilters {
    /// Matches the short code or the description.
    search: Option<String>,
    #[default = 50]
    #[validate(min_value(1), max_value(100))]
    per_page: u64,
}

#[utoipa::path(
    get,
    path = "/api/v1/admin/locations", operation_id = "listLocations",
    tag = "admin",
    params(
        ("search" = Option<String>, Query, description = "Matches the short code or the description"),
        ("page" = Option<u64>, Query, description = "Page number, from 1"),
        ("per_page" = Option<u64>, Query, description = "Locations per page, 1 to 100 (default 50)"),
    ),
    responses((status = 200, body = Page<LocationResource>))
)]
pub async fn index(Query(filters): Query<LocationFilters>) -> laravel::Result<Json<Paginator<LocationResource>>> {
    let search = filters
        .search
        .as_deref()
        .map(str::trim)
        .filter(|search| !search.is_empty());

    let locations = Location::query()
        .when_some(search, |query, search| {
            query.filter(Location::short.contains(search) | Location::long.contains(search))
        })
        .with_count(Location::nodes)
        .order_by(Location::short)
        .order_by(Location::id)
        .paginate(filters.per_page)
        .await?
        .map(LocationResource::from);

    Ok(Json(locations))
}

#[laravel::input(fills = Location)]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct StoreLocation {
    /// A short code, like `fra1`.
    #[validate(required, max_length(60), unique(Location::short))]
    short: String,
    /// A longer description, like `Frankfurt, Germany`.
    #[validate(max_length(191))]
    long: Option<String>,
}

#[utoipa::path(
    post,
    path = "/api/v1/admin/locations", operation_id = "createLocation",
    tag = "admin",
    request_body = StoreLocation,
    responses((status = 201, body = LocationResource), (status = 422))
)]
pub async fn store(Valid(input): Valid<StoreLocation>) -> laravel::Result<(StatusCode, Json<LocationResource>)> {
    let location = create!(Location { ..input }).await?;

    Ok((StatusCode::CREATED, Json(find(location.id).await?)))
}

#[utoipa::path(
    get,
    path = "/api/v1/admin/locations/{location}", operation_id = "getLocation",
    tag = "admin",
    params(("location" = u64, Path)),
    responses((status = 200, body = LocationResource), (status = 404))
)]
pub async fn show(location: Location) -> laravel::Result<Json<LocationResource>> {
    Ok(Json(find(location.id).await?))
}

#[laravel::input(fills = Location)]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct UpdateLocation {
    #[validate(required, max_length(60), unique(Location::short, ignore = route("location")))]
    short: String,
    #[validate(max_length(191))]
    long: Option<String>,
}

#[utoipa::path(
    put,
    path = "/api/v1/admin/locations/{location}", operation_id = "updateLocation",
    tag = "admin",
    params(("location" = u64, Path)),
    request_body = UpdateLocation,
    responses((status = 200, body = LocationResource), (status = 404), (status = 422))
)]
pub async fn update(
    mut location: Location,
    Valid(input): Valid<UpdateLocation>,
) -> laravel::Result<Json<LocationResource>> {
    update!(location { ..input }).await?;

    Ok(Json(find(location.id).await?))
}

/// Delete a location. Refused while nodes are still in it.
#[utoipa::path(
    delete,
    path = "/api/v1/admin/locations/{location}", operation_id = "deleteLocation",
    tag = "admin",
    params(("location" = u64, Path)),
    responses((status = 204), (status = 404), (status = 409, description = "The location still has nodes"))
)]
pub async fn destroy(location: Location) -> laravel::Result<NoContent> {
    if Node::query().filter(Node::location_id.eq(location.id)).exists().await? {
        return Err(laravel::abort_with(409, "Move or delete this location's nodes first."));
    }

    Location::query().filter(Location::id.eq(location.id)).delete().await?;

    Ok(NoContent)
}

async fn find(id: u64) -> laravel::Result<LocationResource> {
    let location = Location::query()
        .filter(Location::id.eq(id))
        .with_count(Location::nodes)
        .first_or_fail()
        .await?;

    Ok(LocationResource::from(location))
}
