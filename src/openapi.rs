use utoipa::OpenApi;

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
    )
)]
pub struct ApiDoc;

pub fn document() -> utoipa::openapi::OpenApi {
    ApiDoc::openapi()
}
