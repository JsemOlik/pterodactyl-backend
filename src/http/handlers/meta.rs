use laravel::prelude::*;
use serde::Serialize;
use utoipa::ToSchema;

use crate::settings::{Settings, Theme};

#[derive(Serialize, ToSchema)]
pub struct Meta {
    pub name: String,
    /// The uploaded logo, for the sidebar, sign-in pages and favicon. None means the default mark.
    pub logo_url: Option<String>,
    /// The theme for browsers where nobody picked one.
    pub default_theme: Theme,
    pub version: &'static str,
}

/// Public panel details the SPA needs before anyone signs in.
#[utoipa::path(get, path = "/api/v1/meta", operation_id = "getMeta", tag = "meta", responses((status = 200, body = Meta)))]
pub async fn show() -> laravel::Result<Json<Meta>> {
    let settings = Settings::load().await?;
    Ok(Json(Meta {
        name: settings.name(),
        logo_url: settings.logo_url(),
        default_theme: settings.default_theme(),
        version: env!("CARGO_PKG_VERSION"),
    }))
}
