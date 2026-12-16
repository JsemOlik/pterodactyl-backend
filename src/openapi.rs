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
        handlers::admin::locations::index,
        handlers::admin::locations::store,
        handlers::admin::locations::show,
        handlers::admin::locations::update,
        handlers::admin::locations::destroy,
        handlers::admin::nodes::index,
        handlers::admin::nodes::store,
        handlers::admin::nodes::show,
        handlers::admin::nodes::update,
        handlers::admin::nodes::destroy,
        handlers::admin::nodes::configuration::show,
        handlers::admin::nodes::deploy_key::store,
        handlers::admin::nodes::token::update,
        handlers::admin::nodes::system_information::show,
        handlers::admin::nodes::allocations::index,
        handlers::admin::nodes::allocations::store,
        handlers::admin::nodes::allocations::update,
        handlers::admin::nodes::allocations::destroy,
        handlers::admin::nodes::allocations::batch::destroy,
        handlers::admin::nodes::allocations::ips::index,
        handlers::admin::tags::index,
        handlers::admin::tags::store,
        handlers::admin::tags::update,
        handlers::admin::tags::destroy,
        handlers::admin::eggs::index,
        handlers::admin::eggs::store,
        handlers::admin::eggs::show,
        handlers::admin::eggs::update,
        handlers::admin::eggs::destroy,
        handlers::admin::eggs::import::store,
        handlers::admin::eggs::import::update,
        handlers::admin::eggs::catalog::index,
        handlers::admin::eggs::catalog::refresh,
        handlers::admin::eggs::catalog::import,
        handlers::admin::eggs::export::show,
        handlers::admin::eggs::variables::store,
        handlers::admin::eggs::variables::update,
        handlers::admin::eggs::variables::destroy,
        handlers::admin::eggs::variable_order::update,
        handlers::admin::servers::index,
        handlers::admin::servers::store,
        handlers::admin::servers::show,
        handlers::admin::servers::update,
        handlers::admin::servers::destroy,
        handlers::admin::servers::build::update,
        handlers::admin::servers::startup::update,
        handlers::admin::servers::suspension::store,
        handlers::admin::servers::suspension::destroy,
        handlers::admin::servers::reinstall::store,
        handlers::admin::mounts::index,
        handlers::admin::mounts::store,
        handlers::admin::mounts::show,
        handlers::admin::mounts::update,
        handlers::admin::mounts::destroy,
        handlers::admin::mounts::eggs::update,
        handlers::admin::mounts::nodes::update,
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
