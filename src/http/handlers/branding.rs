use laravel::prelude::*;
use laravel::storage;

use crate::settings::{LOGO_DIRECTORY, Settings};

/// The panel's logo. Its name changes with its contents, so it's cached for a year.
#[utoipa::path(
    get,
    path = "/api/v1/branding/{file}", operation_id = "getLogo",
    tag = "meta",
    params(("file" = String, Path)),
    responses((status = 200, description = "The image"), (status = 404))
)]
pub async fn show(Params(file): Params<String>) -> laravel::Result<Response> {
    // Only the current logo is served, so the name can't reach any other file.
    if Settings::load().await?.branding.logo.as_deref() != Some(file.as_str()) {
        return Err(laravel::abort(404));
    }
    let bytes = storage::get(&format!("{LOGO_DIRECTORY}/{file}")).await?;
    let content_type = match file.rsplit_once('.').map(|(_, extension)| extension) {
        Some("png") => "image/png",
        Some("jpg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("avif") => "image/avif",
        Some("ico") => "image/x-icon",
        Some("svg") => "image/svg+xml",
        _ => return Err(laravel::abort(404)),
    };

    Ok(bytes.into_response().with_headers([
        ("content-type", content_type),
        ("cache-control", "public, max-age=31536000, immutable"),
        ("x-content-type-options", "nosniff"),
        // An SVG opened on its own can't run anything or load anything.
        (
            "content-security-policy",
            "default-src 'none'; style-src 'unsafe-inline'; sandbox",
        ),
    ]))
}
