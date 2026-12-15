use laravel::auth::{Passwords, ResetPasswordEmail};
use laravel::hash::Password;
use laravel::http::NoContent;
use laravel::mail;
use laravel::rate_limit::{self, Limit};
use laravel::validation::ValidRequest;

use crate::activity::Activity;
use utoipa::ToSchema;

use crate::config::frontend::frontend_url;
use crate::models::User;

#[laravel::input]
#[validate(anyone)]
#[derive(ToSchema)]
pub struct ForgotPassword {
    #[transform(lowercase)]
    #[validate(required, email, max_length(255))]
    email: String,
}

/// Email a password reset link. Responds the same whether or not the address has an account.
#[utoipa::path(
    post,
    path = "/api/v1/auth/password/forgot", operation_id = "forgotPassword",
    tag = "auth",
    request_body = ForgotPassword,
    responses((status = 204), (status = 429, description = "Too many requests"))
)]
pub async fn store(passwords: Passwords<User>, input: ValidRequest<ForgotPassword>) -> laravel::Result<NoContent> {
    let limit = Limit::per_minute(3);
    let key = format!("password-reset:{}", input.request().ip());
    rate_limit::check(&key, limit).await??;
    rate_limit::hit(&key, limit).await?;

    let email = input.email.trim().to_owned();
    passwords
        .send_reset_link_with(&email, async |user, token| {
            let url = frontend_url(&format!("/password/reset/{token}"), &[("email", &email)])?;

            mail::to(&user).queue(ResetPasswordEmail { url, token }).await
        })
        .await?;

    Ok(NoContent)
}

#[laravel::input]
#[validate(anyone)]
#[derive(ToSchema)]
pub struct ResetPassword {
    #[validate(required)]
    token: String,
    #[transform(lowercase)]
    #[validate(required, email)]
    email: String,
    #[validate(required, password, confirmed)]
    #[schema(value_type = String, format = Password)]
    password: Password,
    #[schema(value_type = String, format = Password)]
    #[allow(dead_code)]
    password_confirmation: Option<Password>,
}

/// Set a new password with the token from a reset link. Signs the user out everywhere; they sign in again after.
#[utoipa::path(
    post,
    path = "/api/v1/auth/password/reset", operation_id = "resetPassword",
    tag = "auth",
    request_body = ResetPassword,
    responses((status = 204), (status = 422, description = "Invalid or expired token, or a weak password"))
)]
pub async fn update(passwords: Passwords<User>, input: ValidRequest<ResetPassword>) -> laravel::Result<NoContent> {
    let user = passwords
        .reset(input.email.trim(), &input.token, &input.password)
        .await?;

    Activity::event("auth:password-reset", input.request())
        .actor(&user)
        .subject(&user)
        .log()
        .await?;

    Ok(NoContent)
}
