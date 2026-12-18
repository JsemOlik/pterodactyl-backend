//! The server's icon, shown in the server list and beside its name.

use laravel::http::UploadedFile;
use laravel::model::update;
use laravel::prelude::*;
use laravel::storage;
use laravel::validation::{ValidRequest, invalid};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use utoipa::ToSchema;

use super::{ServerResource, resource};
use crate::http::server_access::{ClientServer, ServerAccess};
use crate::permissions::Permission;
use crate::servers::ICON_DIRECTORY;

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct UploadIcon {
    /// A PNG, JPEG, WebP or GIF image of at most 1 MiB. The panel shows it as a square.
    #[schema(value_type = String, format = Binary)]
    #[validate(required, image, max_kilobytes(1024))]
    icon: UploadedFile,
}

/// Replace the server's icon.
#[utoipa::path(
    post,
    path = "/api/v1/servers/{server}/icon", operation_id = "uploadServerIcon",
    tag = "servers",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    request_body(content = UploadIcon, content_type = "multipart/form-data"),
    responses((status = 200, body = ServerResource), (status = 403), (status = 404), (status = 409), (status = 422))
)]
pub async fn store(mut access: ClientServer, input: ValidRequest<UploadIcon>) -> laravel::Result<Json<ServerResource>> {
    access.authorize(Permission::SettingsRename)?;
    let Some(extension) = input.icon.extension().and_then(icon_extension) else {
        invalid!(icon => "Upload a PNG, JPEG, WebP or GIF image.");
    };
    let bytes = input.icon.bytes().await?;

    // Named after its contents, so browsers may cache it forever and a new icon gets a new URL.
    let name = format!("{}.{extension}", &hex::encode(Sha256::digest(&bytes))[..40]);
    storage::put(&format!("{ICON_DIRECTORY}/{name}"), &bytes).await?;
    replace(&mut access.0, Some(name)).await?;

    access.activity("server:settings.icon", input.request()).log().await?;

    Ok(Json(resource(&access).await?))
}

/// Remove the server's icon.
#[utoipa::path(
    delete,
    path = "/api/v1/servers/{server}/icon", operation_id = "deleteServerIcon",
    tag = "servers",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    responses((status = 200, body = ServerResource), (status = 403), (status = 404), (status = 409))
)]
pub async fn destroy(mut access: ClientServer, request: Request) -> laravel::Result<Json<ServerResource>> {
    access.authorize(Permission::SettingsRename)?;
    if access.server.icon.is_some() {
        replace(&mut access.0, None).await?;
        access
            .activity("server:settings.icon", &request)
            .property("removed", true)
            .log()
            .await?;
    }

    Ok(Json(resource(&access).await?))
}

#[derive(Deserialize)]
pub struct IconParams {
    file: String,
}

/// The server's icon. Its name changes with its contents, so it's cached for a year.
#[utoipa::path(
    get,
    path = "/api/v1/servers/{server}/icon/{file}", operation_id = "getServerIcon",
    tag = "servers",
    params(
        ("server" = String, Path, description = "The server's UUID or short id"),
        ("file" = String, Path),
    ),
    responses((status = 200, description = "The image"), (status = 404))
)]
pub async fn show(access: ServerAccess, Params(params): Params<IconParams>) -> laravel::Result<Response> {
    // Only the server's current icon is served, so the name can't reach any other file.
    if access.server.icon.as_deref() != Some(params.file.as_str()) {
        return Err(laravel::abort(404));
    }
    let content_type = match params.file.rsplit_once('.').map(|(_, extension)| extension) {
        Some("png") => "image/png",
        Some("jpg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        _ => return Err(laravel::abort(404)),
    };
    let bytes = storage::get(&format!("{ICON_DIRECTORY}/{}", params.file)).await?;

    Ok(bytes.into_response().with_headers([
        ("content-type", content_type),
        ("cache-control", "private, max-age=31536000, immutable"),
        ("x-content-type-options", "nosniff"),
    ]))
}

/// Saves the new icon on the server, then deletes the file of the one it replaces.
async fn replace(access: &mut ServerAccess, icon: Option<String>) -> laravel::Result<()> {
    let previous = access.server.icon.clone();
    let server = &mut access.server;
    update!(server { icon: icon.clone() }).await?;
    if let Some(previous) = previous.filter(|previous| Some(previous) != icon.as_ref()) {
        storage::delete(&format!("{ICON_DIRECTORY}/{previous}")).await?;
    }

    Ok(())
}

/// The extension an icon is stored with. BMP passes `image` but isn't worth keeping.
fn icon_extension(detected: &str) -> Option<&'static str> {
    match detected {
        "png" => Some("png"),
        "jpg" | "jpeg" => Some("jpg"),
        "gif" => Some("gif"),
        "webp" => Some("webp"),
        _ => None,
    }
}
