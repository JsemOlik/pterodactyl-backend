use laravel::auth::Auth;
use laravel::prelude::*;
use laravel::rate_limit::{self, Limit};
use laravel::validation::{ValidRequest, invalid};
use utoipa::ToSchema;

use super::{LoginResult, PendingLogin};
use crate::activity::Activity;
use crate::models::User;
use crate::passkeys;
use crate::two_factor;

#[laravel::input]
#[validate(anyone)]
#[derive(ToSchema)]
pub struct Checkpoint {
    /// The 6-digit code from the user's authenticator app. One of `code`, `recovery_code` and `passkey` is needed.
    #[validate(max_length(16))]
    code: Option<String>,
    /// One of the user's recovery codes, used instead of `code`.
    #[validate(max_length(32))]
    recovery_code: Option<String>,
    /// One of the user's passkeys, used instead of `code`: its answer to `POST /api/v1/auth/login/passkey/options`,
    /// as the browser's `PublicKeyCredential.toJSON()` gives it.
    #[schema(value_type = Option<Object>)]
    passkey: Option<serde_json::Value>,
}

/// Finish signing in with a TOTP code, a recovery code or a passkey, after `/api/v1/auth/login` asked for one.
#[utoipa::path(
    post,
    path = "/api/v1/auth/login/checkpoint", operation_id = "loginCheckpoint",
    tag = "auth",
    request_body = Checkpoint,
    responses(
        (status = 200, body = LoginResult),
        (status = 422, description = "Wrong code, or no sign-in is waiting for one"),
        (status = 429, description = "Too many failed attempts"),
    )
)]
pub async fn store(auth: Auth<User>, checkpoint: ValidRequest<Checkpoint>) -> laravel::Result<Json<LoginResult>> {
    let request = checkpoint.request();
    let pending = PendingLogin::current(request)?;
    let user = match &pending {
        Some(pending) => User::find(pending.user_id).await?,
        None => None,
    };
    let (Some(pending), Some(user)) = (pending, user) else {
        PendingLogin::finish(request)?;
        invalid!(code => "Your sign-in attempt has expired. Please sign in again.");
    };

    let limit = Limit::per_minute(5);
    let key = format!("login-checkpoint:{}|{}", user.id, request.ip());
    rate_limit::check(&key, limit).await??;

    if checkpoint.code.is_none() && checkpoint.recovery_code.is_none() && checkpoint.passkey.is_none() {
        invalid!(code => "Enter the code from your authenticator app.");
    }

    let accepted = match (&checkpoint.passkey, &checkpoint.recovery_code, &checkpoint.code) {
        // Only a passkey of the user whose password was just checked will do.
        (Some(passkey), _, _) => passkeys::verify(request, passkey)
            .await?
            .is_some_and(|(owner, _)| owner.id == user.id),
        (None, Some(recovery_code), _) => two_factor::use_recovery_code(&user, recovery_code).await?,
        (None, None, Some(code)) => two_factor::verify(&user, code).await?,
        (None, None, None) => false,
    };

    if !accepted {
        rate_limit::hit(&key, limit).await?;
        if checkpoint.passkey.is_some() {
            invalid!(passkey => "That passkey isn't one of yours, or it couldn't be verified.");
        }
        match checkpoint.recovery_code {
            Some(_) => invalid!(recovery_code => "That recovery code is invalid or has already been used."),
            None => invalid!(code => "That code is invalid or has already been used."),
        }
    }

    rate_limit::clear(&key).await?;
    PendingLogin::finish(request)?;
    auth.login(&user).remember(pending.remember).await?;
    let method = if checkpoint.passkey.is_some() {
        "passkey"
    } else if checkpoint.recovery_code.is_some() {
        "recovery_code"
    } else {
        "totp"
    };
    Activity::event("auth:checkpoint", request)
        .actor(&user)
        .subject(&user)
        .property("method", method)
        .log()
        .await?;

    Ok(Json(LoginResult::complete(&user).await?))
}
