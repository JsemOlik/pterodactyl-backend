use laravel::auth::Auth;
use laravel::prelude::*;
use laravel::rate_limit::{self, Limit};
use laravel::validation::{ValidRequest, invalid};
use utoipa::ToSchema;

use super::{LoginResult, PendingLogin};
use crate::activity::Activity;
use crate::models::User;
use crate::two_factor;

#[laravel::input]
#[validate(anyone)]
#[derive(ToSchema)]
pub struct Checkpoint {
    /// The 6-digit code from the user's authenticator app.
    #[validate(required_without(recovery_code), max_length(16))]
    code: Option<String>,
    /// One of the user's recovery codes, used instead of `code`.
    #[validate(max_length(32))]
    recovery_code: Option<String>,
}

/// Finish signing in with a TOTP code or a recovery code, after `/api/v1/auth/login` asked for one.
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

    let accepted = match (&checkpoint.code, &checkpoint.recovery_code) {
        (_, Some(recovery_code)) => two_factor::use_recovery_code(&user, recovery_code).await?,
        (Some(code), None) => two_factor::verify(&user, code).await?,
        (None, None) => false,
    };

    if !accepted {
        rate_limit::hit(&key, limit).await?;
        match checkpoint.recovery_code {
            Some(_) => invalid!(recovery_code => "That recovery code is invalid or has already been used."),
            None => invalid!(code => "That code is invalid or has already been used."),
        }
    }

    rate_limit::clear(&key).await?;
    PendingLogin::finish(request)?;
    auth.login(&user).remember(pending.remember).await?;
    let method = if checkpoint.recovery_code.is_some() {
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
