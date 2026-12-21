use laravel::auth::Authenticated;
use laravel::hash::Password;
use laravel::http::NoContent;
use laravel::model::update;
use laravel::prelude::*;
use laravel::validation::{ValidRequest, invalid};
use serde::Serialize;
use utoipa::ToSchema;

use crate::activity::Activity;
use crate::models::{RecoveryCode, User};
use crate::settings::Settings;
use crate::two_factor;

/// A new secret for the user to add to their authenticator app.
#[derive(Serialize, ToSchema)]
pub struct TwoFactorSetup {
    /// The base32 secret, for typing in by hand.
    pub secret: String,
    /// An `otpauth://` URL to render as a QR code.
    pub otpauth_url: String,
}

/// Start setting up two-factor authentication. Replaces any setup that wasn't confirmed.
#[utoipa::path(
    post,
    path = "/api/v1/account/two-factor", operation_id = "setupTwoFactor",
    tag = "account",
    responses((status = 200, body = TwoFactorSetup), (status = 409, description = "Already enabled"))
)]
pub async fn store(Authenticated(mut user): Authenticated<User>) -> laravel::Result<Json<TwoFactorSetup>> {
    if user.has_two_factor() {
        return Err(laravel::abort_with(
            409,
            "Two-factor authentication is already enabled.",
        ));
    }

    let secret = two_factor::new_secret();
    let issuer = Settings::load().await?.name();
    let otpauth_url = two_factor::authenticator(&secret, &user.email, issuer)?.to_url()?;
    update!(user {
        totp_secret: &secret,
        totp_last_step: None
    })
    .await?;

    Ok(Json(TwoFactorSetup { secret, otpauth_url }))
}

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct EnableTwoFactor {
    /// A code from the authenticator app, proving it was set up correctly.
    #[validate(required, max_length(16))]
    code: String,
    #[validate(required, current_password)]
    #[schema(value_type = String, format = Password)]
    password: Password,
}

#[derive(Serialize, ToSchema)]
pub struct RecoveryCodes {
    /// Shown once. Each code signs the user in a single time if they lose their authenticator.
    pub recovery_codes: Vec<String>,
}

/// Confirm the setup with a code from the authenticator app and turn two-factor authentication on.
#[utoipa::path(
    put,
    path = "/api/v1/account/two-factor", operation_id = "enableTwoFactor",
    tag = "account",
    request_body = EnableTwoFactor,
    responses((status = 200, body = RecoveryCodes), (status = 422, description = "Wrong code or password"))
)]
pub async fn update(
    Authenticated(mut user): Authenticated<User>,
    input: ValidRequest<EnableTwoFactor>,
) -> laravel::Result<Json<RecoveryCodes>> {
    if user.has_two_factor() {
        return Err(laravel::abort_with(
            409,
            "Two-factor authentication is already enabled.",
        ));
    }
    if user.totp_secret.is_none() {
        invalid!(code => "Start setting up two-factor authentication first.");
    }
    if !two_factor::verify(&user, &input.code).await? {
        invalid!(code => "That code is invalid. Check your authenticator app's clock and try again.");
    }

    update!(user {
        totp_enabled_at: laravel::now()
    })
    .await?;
    let recovery_codes = two_factor::regenerate_recovery_codes(&user).await?;
    Activity::event("user:two-factor.create", input.request())
        .actor(&user)
        .subject(&user)
        .log()
        .await?;

    Ok(Json(RecoveryCodes { recovery_codes }))
}

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct DisableTwoFactor {
    #[validate(required, current_password)]
    #[schema(value_type = String, format = Password)]
    password: Password,
}

/// Turn two-factor authentication off and delete the recovery codes.
#[utoipa::path(
    delete,
    path = "/api/v1/account/two-factor", operation_id = "disableTwoFactor",
    tag = "account",
    request_body = DisableTwoFactor,
    responses(
        (status = 204),
        (status = 409, description = "The panel requires it of this user"),
        (status = 422, description = "Wrong password"),
    )
)]
pub async fn destroy(
    Authenticated(mut user): Authenticated<User>,
    input: ValidRequest<DisableTwoFactor>,
) -> laravel::Result<NoContent> {
    if two_factor::required(&user).await? {
        return Err(laravel::abort_with(
            409,
            "This panel requires two-factor authentication, so it can't be turned off.",
        ));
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

    Activity::event("user:two-factor.delete", input.request())
        .actor(&user)
        .subject(&user)
        .log()
        .await?;

    Ok(NoContent)
}
