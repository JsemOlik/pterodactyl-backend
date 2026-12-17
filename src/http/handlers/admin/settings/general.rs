use laravel::auth::Authenticated;
use laravel::prelude::*;
use laravel::validation::ValidRequest;
use utoipa::ToSchema;

use super::SettingsResource;
use crate::activity::Activity;
use crate::models::User;
use crate::settings::Settings;

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct UpdateGeneral {
    #[validate(required, max_length(191))]
    name: String,
}

/// Change the panel's name.
#[utoipa::path(
    put,
    path = "/api/v1/admin/settings/general", operation_id = "updateGeneralSettings",
    tag = "admin",
    request_body = UpdateGeneral,
    responses((status = 200, body = SettingsResource), (status = 422))
)]
pub async fn update(
    Authenticated(admin): Authenticated<User>,
    input: ValidRequest<UpdateGeneral>,
) -> laravel::Result<Json<SettingsResource>> {
    let mut general = Settings::load().await?.general;
    general.name = Some(input.name.trim().to_owned());
    Settings::save_general(&general).await?;

    Activity::event("admin:settings.general", input.request())
        .actor(&admin)
        .log()
        .await?;

    Ok(Json(SettingsResource::new(&Settings::load().await?)?))
}
