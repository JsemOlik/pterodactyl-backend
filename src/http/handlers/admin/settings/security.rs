use laravel::auth::Authenticated;
use laravel::prelude::*;
use laravel::validation::{ValidRequest, invalid};
use utoipa::ToSchema;

use super::SettingsResource;
use crate::activity::Activity;
use crate::models::User;
use crate::settings::{Security, Settings, TwoFactorPolicy};

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct UpdateSecurity {
    two_factor: TwoFactorPolicy,
}

/// Choose who must have two-factor authentication. Admins need it on their own account before they can ask others
/// for it.
#[utoipa::path(
    put,
    path = "/api/v1/admin/settings/security", operation_id = "updateSecuritySettings",
    tag = "admin",
    request_body = UpdateSecurity,
    responses((status = 200, body = SettingsResource), (status = 422))
)]
pub async fn update(
    Authenticated(admin): Authenticated<User>,
    input: ValidRequest<UpdateSecurity>,
) -> laravel::Result<Json<SettingsResource>> {
    if input.two_factor != TwoFactorPolicy::Optional && !admin.has_two_factor() {
        invalid!(two_factor => "Set up two-factor authentication on your own account first.");
    }

    Settings::save_security(&Security {
        two_factor: input.two_factor,
    })
    .await?;

    Activity::event("admin:settings.security", input.request())
        .actor(&admin)
        .property("two_factor", input.two_factor)
        .log()
        .await?;

    Ok(Json(SettingsResource::new(&Settings::load().await?)?))
}
