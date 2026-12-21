use laravel::auth::Authenticated;
use laravel::prelude::*;
use laravel::validation::{ValidRequest, invalid};
use utoipa::ToSchema;

use super::SettingsResource;
use crate::activity::Activity;
use crate::addons;
use crate::models::User;
use crate::settings::{Integrations, Settings};

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct UpdateIntegrations {
    /// From <https://console.curseforge.com>. Empty or `null` removes the saved one.
    #[validate(max_length(255))]
    curseforge_key: Option<String>,
}

/// Save the keys other services need. A CurseForge key turns CurseForge on in the plugin and mod browser, once
/// CurseForge has accepted it.
#[utoipa::path(
    put,
    path = "/api/v1/admin/settings/integrations", operation_id = "updateIntegrationSettings",
    tag = "admin",
    request_body = UpdateIntegrations,
    responses(
        (status = 200, body = SettingsResource),
        (status = 422, description = "CurseForge refused the key"),
        (status = 502, description = "CurseForge couldn't be reached to check it")
    )
)]
pub async fn update(
    Authenticated(admin): Authenticated<User>,
    input: ValidRequest<UpdateIntegrations>,
) -> laravel::Result<Json<SettingsResource>> {
    let key = input
        .curseforge_key
        .as_deref()
        .map(str::trim)
        .filter(|key| !key.is_empty());
    if let Some(key) = key {
        // It's sent as a header, which can't hold just anything.
        if !key.bytes().all(|byte| byte.is_ascii_graphic()) {
            invalid!(curseforge_key => "A key has no spaces or special letters in it. Copy it again.");
        }
        if let Some(reason) = addons::check_curseforge_key(key).await? {
            invalid!(curseforge_key => reason);
        }
    }

    Settings::save_integrations(&Integrations {
        curseforge_key: key.map(laravel::crypt::encrypt_string).transpose()?,
    })
    .await?;

    Activity::event("admin:settings.integrations", input.request())
        .actor(&admin)
        .log()
        .await?;

    Ok(Json(SettingsResource::new(&Settings::load().await?)?))
}
