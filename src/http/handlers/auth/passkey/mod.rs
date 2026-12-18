pub mod options;

use laravel::auth::Auth;
use laravel::prelude::*;
use laravel::rate_limit::{self, Limit};
use laravel::validation::{ValidRequest, invalid};
use utoipa::ToSchema;

use super::LoginResult;
use crate::activity::Activity;
use crate::models::User;
use crate::passkeys;

#[laravel::input]
#[validate(anyone)]
#[derive(ToSchema)]
pub struct PasskeyLogin {
    /// The passkey's answer, as the browser's `PublicKeyCredential.toJSON()` gives it.
    #[validate(required)]
    #[schema(value_type = Object)]
    credential: serde_json::Value,
    #[serde(default)]
    remember: bool,
}

/// Sign in with a passkey, after `POST /api/v1/auth/login/passkey/options`. A passkey proves both who the user is and
/// that they unlocked their device, so two-factor authentication isn't asked for.
#[utoipa::path(
    post,
    path = "/api/v1/auth/login/passkey", operation_id = "passkeyLogin",
    tag = "auth",
    request_body = PasskeyLogin,
    responses(
        (status = 200, body = LoginResult),
        (status = 422, description = "The passkey wasn't recognised"),
        (status = 429, description = "Too many failed attempts"),
    )
)]
pub async fn store(auth: Auth<User>, login: ValidRequest<PasskeyLogin>) -> laravel::Result<Json<LoginResult>> {
    let request = login.request();
    let limit = Limit::per_minute(10);
    let key = format!("login-passkey:{}", request.ip());
    rate_limit::check(&key, limit).await??;

    let Some((user, passkey)) = passkeys::verify(request, &login.credential).await? else {
        rate_limit::hit(&key, limit).await?;
        invalid!(credential => "That passkey wasn't recognised. It may have been removed from your account.");
    };

    rate_limit::clear(&key).await?;
    auth.login(&user).remember(login.remember).await?;
    Activity::event("auth:success", request)
        .actor(&user)
        .subject(&user)
        .property("method", "passkey")
        .property("passkey", &passkey.name)
        .log()
        .await?;

    Ok(Json(LoginResult::complete(&user).await?))
}
