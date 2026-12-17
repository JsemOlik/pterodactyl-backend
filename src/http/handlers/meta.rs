use laravel::prelude::*;
use serde::Serialize;
use utoipa::ToSchema;

use crate::settings::Settings;

#[derive(Serialize, ToSchema)]
pub struct Meta {
    pub name: String,
    pub version: &'static str,
}

/// Public panel details the SPA needs before anyone signs in.
#[utoipa::path(get, path = "/api/v1/meta", operation_id = "getMeta", tag = "meta", responses((status = 200, body = Meta)))]
pub async fn show() -> laravel::Result<Json<Meta>> {
    Ok(Json(Meta {
        name: Settings::load().await?.name(),
        version: env!("CARGO_PKG_VERSION"),
    }))
}
