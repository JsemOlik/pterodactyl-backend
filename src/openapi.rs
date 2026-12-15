use utoipa::{OpenApi, ToSchema};

use crate::http::handlers;

/// The `/api/v1` contract the SPA's client is generated from. Every route under `/api/v1` must be listed here;
/// `tests/openapi.rs` fails when one is missing.
#[derive(OpenApi)]
#[openapi(
    info(title = "Pterodactyl Panel API", version = env!("CARGO_PKG_VERSION")),
    paths(
        handlers::meta::show,
        handlers::openapi::show,
        handlers::auth::session::store,
        handlers::auth::session::destroy,
        handlers::auth::checkpoint::store,
        handlers::auth::password::store,
        handlers::auth::password::update,
        handlers::account::show,
        handlers::account::two_factor::store,
        handlers::account::two_factor::update,
        handlers::account::two_factor::destroy,
        handlers::account::email::update,
        handlers::account::password::update,
        handlers::account::activity::index,
        handlers::account::ssh_keys::index,
        handlers::account::ssh_keys::store,
        handlers::account::ssh_keys::destroy,
        handlers::account::api_keys::index,
        handlers::account::api_keys::store,
        handlers::account::api_keys::destroy,
    )
)]
pub struct ApiDoc;

pub fn document() -> utoipa::openapi::OpenApi {
    ApiDoc::openapi()
}

/// How a paginated list is serialized. Only describes the shape for the document; handlers return
/// `laravel::pagination::Paginator`.
#[derive(ToSchema)]
#[allow(dead_code)]
pub struct Page<T> {
    data: Vec<T>,
    current_page: u64,
    last_page: u64,
    per_page: u64,
    total: u64,
    from: Option<u64>,
    to: Option<u64>,
    next_page_url: Option<String>,
    prev_page_url: Option<String>,
}
