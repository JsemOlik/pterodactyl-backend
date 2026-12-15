use laravel::prelude::*;

/// The OpenAPI document for this API.
#[utoipa::path(get, path = "/api/v1/openapi.json", tag = "meta", responses((status = 200, description = "OpenAPI 3.1 document")))]
pub async fn show() -> Json<utoipa::openapi::OpenApi> {
    Json(crate::openapi::document())
}
