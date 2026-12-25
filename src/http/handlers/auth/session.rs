use laravel::auth::Auth;
use laravel::hash::{self, Password};
use laravel::http::NoContent;
use laravel::prelude::*;
use laravel::rate_limit::{self, Limit};
use laravel::validation::{ValidRequest, invalid};
use utoipa::ToSchema;

use super::{LoginResult, PendingLogin};
use crate::activity::Activity;
use crate::impersonation::Impersonation;
use crate::models::{Passkey, User};

#[laravel::input]
#[validate(anyone)]
#[derive(ToSchema)]
pub struct Login {
    /// A username or an email address.
    #[validate(required, max_length(255))]
    user: String,
    #[validate(required)]
    #[schema(value_type = String, format = Password)]
    password: Password,
    #[serde(default)]
    remember: bool,
}

/// Sign in with a username or email address and a password. Users with two-factor authentication enabled must then
/// finish signing in at `/api/v1/auth/login/checkpoint`.
#[utoipa::path(
    post,
    path = "/api/v1/auth/login", operation_id = "login",
    tag = "auth",
    request_body = Login,
    responses(
        (status = 200, body = LoginResult),
        (status = 422, description = "Invalid credentials"),
        (status = 429, description = "Too many failed attempts"),
    )
)]
pub async fn store(auth: Auth<User>, login: ValidRequest<Login>) -> laravel::Result<Json<LoginResult>> {
    let limit = Limit::per_minute(5);
    let key = format!("login:{}|{}", login.user.trim().to_lowercase(), login.request().ip());

    rate_limit::check(&key, limit).await??;

    let user = User::find_by_login(&login.user).await?;
    let user = match user {
        Some(user) if hash::check(&login.password, &user.password).await => user,
        user => {
            rate_limit::hit(&key, limit).await?;
            if let Some(user) = &user {
                Activity::event("auth:fail", login.request())
                    .subject(user)
                    .log()
                    .await?;
            }
            invalid!(user => "These credentials do not match our records.");
        }
    };

    rate_limit::clear(&key).await?;

    if user.has_two_factor() {
        PendingLogin::start(login.request(), &user, login.remember)?;
        let passkey_available = Passkey::query().filter(Passkey::user_id.eq(user.id)).exists().await?;
        return Ok(Json(LoginResult::two_factor_required(passkey_available)));
    }

    auth.login(&user).remember(login.remember).await?;
    Activity::event("auth:success", login.request())
        .actor(&user)
        .subject(&user)
        .log()
        .await?;

    Ok(Json(LoginResult::complete(&user).await?))
}

/// Sign out of the current session. While impersonating, that's the admin: signing out also ends "remember me" on
/// the user's other devices, which mustn't happen to whoever is being impersonated.
#[utoipa::path(post, path = "/api/v1/auth/logout", operation_id = "logout", tag = "auth", responses((status = 204)))]
pub async fn destroy(auth: Auth<User>, request: Request) -> laravel::Result<NoContent> {
    if let Some(impersonation) = Impersonation::current(&request) {
        impersonation.stop(&auth, &request).await?;
    }
    auth.logout().await?;

    Ok(NoContent)
}
