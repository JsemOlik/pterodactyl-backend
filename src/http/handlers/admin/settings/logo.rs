use laravel::auth::Authenticated;
use laravel::http::UploadedFile;
use laravel::prelude::*;
use laravel::storage;
use laravel::validation::{ValidRequest, invalid};
use sha2::{Digest, Sha256};
use utoipa::ToSchema;

use super::SettingsResource;
use crate::activity::Activity;
use crate::models::User;
use crate::settings::{Branding, LOGO_DIRECTORY, Settings};

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct UploadLogo {
    /// An SVG, PNG, JPEG, WebP, AVIF, GIF or ICO image of at most 2 MiB.
    #[schema(value_type = String, format = Binary)]
    #[validate(required, file, max_kilobytes(2048))]
    logo: UploadedFile,
}

/// Replace the panel's logo, shown in the sidebar, on the sign-in pages, as the favicon and in emails.
#[utoipa::path(
    post,
    path = "/api/v1/admin/settings/logo", operation_id = "uploadLogo",
    tag = "admin",
    request_body(content = UploadLogo, content_type = "multipart/form-data"),
    responses((status = 200, body = SettingsResource), (status = 422))
)]
pub async fn store(
    Authenticated(admin): Authenticated<User>,
    input: ValidRequest<UploadLogo>,
) -> laravel::Result<Json<SettingsResource>> {
    let bytes = input.logo.bytes().await?;
    let Some(extension) = image_extension(input.logo.content_type(), &bytes) else {
        invalid!(logo => "Upload an SVG, PNG, JPEG, WebP, AVIF, GIF or ICO image.");
    };
    if extension == "svg" && has_active_content(&bytes) {
        invalid!(logo => "SVG logos can't contain scripts, event handlers or embedded documents.");
    }

    // Named after its contents, so browsers may cache it forever and a new logo gets a new URL.
    let digest = Sha256::digest(&bytes);
    let name = format!("{}.{extension}", &hex::encode(digest)[..40]);
    storage::put(&format!("{LOGO_DIRECTORY}/{name}"), &bytes).await?;
    replace(Some(name)).await?;

    Activity::event("admin:settings.logo", input.request())
        .actor(&admin)
        .log()
        .await?;

    Ok(Json(SettingsResource::new(&Settings::load().await?)?))
}

/// Remove the logo, going back to the default mark.
#[utoipa::path(
    delete,
    path = "/api/v1/admin/settings/logo", operation_id = "deleteLogo",
    tag = "admin",
    responses((status = 200, body = SettingsResource))
)]
pub async fn destroy(
    Authenticated(admin): Authenticated<User>,
    request: Request,
) -> laravel::Result<Json<SettingsResource>> {
    replace(None).await?;

    Activity::event("admin:settings.logo", &request)
        .actor(&admin)
        .property("removed", true)
        .log()
        .await?;

    Ok(Json(SettingsResource::new(&Settings::load().await?)?))
}

/// Saves the new logo, then deletes the file of the one it replaces.
async fn replace(logo: Option<String>) -> laravel::Result<()> {
    let previous = Settings::load().await?.branding.logo;
    Settings::save_branding(&Branding { logo: logo.clone() }).await?;
    if let Some(previous) = previous.filter(|previous| Some(previous) != logo.as_ref()) {
        storage::delete(&format!("{LOGO_DIRECTORY}/{previous}")).await?;
    }

    Ok(())
}

/// The extension for an image the panel accepts as its logo, from the file's contents.
fn image_extension(content_type: Option<&str>, bytes: &[u8]) -> Option<&'static str> {
    match content_type {
        Some("image/png") => Some("png"),
        Some("image/jpeg") => Some("jpg"),
        Some("image/gif") => Some("gif"),
        Some("image/webp") => Some("webp"),
        Some("image/avif") => Some("avif"),
        Some("image/x-icon" | "image/vnd.microsoft.icon") => Some("ico"),
        _ => is_svg(bytes).then_some("svg"),
    }
}

/// SVG has no signature: it's XML whose root element is `<svg`.
fn is_svg(bytes: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    let mut rest = text.trim_start_matches('\u{feff}').trim_start();
    // Skip the XML declaration, comments and a doctype before the root element.
    loop {
        if let Some(after) = rest.strip_prefix("<?") {
            rest = after.split_once("?>").map_or("", |(_, tail)| tail).trim_start();
        } else if let Some(after) = rest.strip_prefix("<!--") {
            rest = after.split_once("-->").map_or("", |(_, tail)| tail).trim_start();
        } else if let Some(after) = rest.strip_prefix("<!") {
            rest = after.split_once('>').map_or("", |(_, tail)| tail).trim_start();
        } else {
            break;
        }
    }

    rest.starts_with("<svg")
}

/// Whether an SVG could run anything if opened on its own. It's also served with a sandboxing CSP.
fn has_active_content(bytes: &[u8]) -> bool {
    let text = String::from_utf8_lossy(bytes).to_ascii_lowercase();
    let tags = [
        "<script",
        "<foreignobject",
        "<iframe",
        "<embed",
        "<object",
        "javascript:",
    ];
    if tags.iter().any(|tag| text.contains(tag)) {
        return true;
    }

    // Event handler attributes, like `onload=`.
    text.match_indices("on").any(|(index, _)| {
        let before = text[..index].chars().next_back();
        let name: String = text[index + 2..]
            .chars()
            .take_while(char::is_ascii_alphabetic)
            .collect();
        let after = text[index + 2 + name.len()..].trim_start();
        before.is_some_and(char::is_whitespace) && !name.is_empty() && after.starts_with('=')
    })
}

#[cfg(test)]
mod tests {
    use super::{has_active_content, is_svg};

    #[test]
    fn svgs_are_recognized_by_their_root_element() {
        assert!(is_svg(b"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>"));
        assert!(is_svg(
            b"\xef\xbb\xbf<?xml version=\"1.0\"?>\n<!-- logo -->\n<!DOCTYPE svg>\n<svg viewBox=\"0 0 1 1\"/>"
        ));
        assert!(!is_svg(b"<html><svg></svg></html>"));
        assert!(!is_svg(b"plain text"));
    }

    #[test]
    fn scripts_and_handlers_are_found() {
        assert!(has_active_content(b"<svg><script>alert(1)</script></svg>"));
        assert!(has_active_content(b"<svg onload=\"alert(1)\"></svg>"));
        assert!(has_active_content(b"<svg><a href=\"javascript:alert(1)\"/></svg>"));
        assert!(has_active_content(b"<svg><foreignObject/></svg>"));
        assert!(!has_active_content(
            b"<svg><text>Lemon tones</text><path d=\"M0 0\"/></svg>"
        ));
    }
}
