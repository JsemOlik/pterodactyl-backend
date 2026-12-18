use laravel::auth::Authenticated;
use laravel::http::NoContent;
use laravel::model::update;
use laravel::prelude::*;

use crate::activity::Activity;
use crate::models::{AdminAccess, RecoveryCode, User};

/// Turn off a user's two-factor authentication, for when they've lost their device and recovery codes.
#[utoipa::path(
    delete,
    path = "/api/v1/admin/users/{user}/two-factor", operation_id = "disableUserTwoFactor",
    tag = "admin",
    params(("user" = u64, Path)),
    responses((status = 204), (status = 404))
)]
pub async fn destroy(
    Authenticated(admin): Authenticated<User>,
    mut user: User,
    request: Request,
) -> laravel::Result<NoContent> {
    if !admin.root_admin && AdminAccess::of(&user).await?.any() {
        return Err(super::only_root_admins());
    }
    update!(user {
        totp_secret: None,
        totp_enabled_at: None,
        totp_last_step: None
    })
    .await?;
    RecoveryCode::query()
        .filter(RecoveryCode::user_id.eq(user.id))
        .delete()
        .await?;

    Activity::event("admin:user.two-factor.delete", &request)
        .actor(&admin)
        .subject(&user)
        .log()
        .await?;

    Ok(NoContent)
}
