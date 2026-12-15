use laravel::auth::{Auth, Authenticated};
use laravel::hash::Password;
use laravel::http::NoContent;
use laravel::validation::ValidRequest;
use utoipa::ToSchema;

use crate::activity::Activity;
use crate::models::User;

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct UpdatePassword {
    #[validate(required, current_password)]
    #[schema(value_type = String, format = Password)]
    current_password: Password,
    #[validate(required, password, confirmed)]
    #[schema(value_type = String, format = Password)]
    password: Password,
    #[schema(value_type = String, format = Password)]
    #[allow(dead_code)]
    password_confirmation: Option<Password>,
}

/// Change the account's password. Signs out every other session; this one stays signed in.
#[utoipa::path(
    put,
    path = "/api/v1/account/password", operation_id = "updatePassword",
    tag = "account",
    request_body = UpdatePassword,
    responses((status = 204), (status = 422, description = "Wrong current password, or a weak new one"))
)]
pub async fn update(
    auth: Auth<User>,
    Authenticated(user): Authenticated<User>,
    input: ValidRequest<UpdatePassword>,
) -> laravel::Result<NoContent> {
    auth.update_password(&input.password).await?;

    Activity::event("user:account.password-changed", input.request())
        .actor(&user)
        .subject(&user)
        .log()
        .await?;

    Ok(NoContent)
}
