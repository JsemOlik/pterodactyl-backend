use laravel::auth::Authenticated;
use laravel::hash::Password;
use laravel::model::update;
use laravel::prelude::*;
use laravel::validation::ValidRequest;
use utoipa::ToSchema;

use super::AccountResource;
use crate::activity::Activity;
use crate::models::User;

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct UpdateEmail {
    #[transform(lowercase)]
    #[validate(required, email, max_length(255), unique(User::email, ignore = user))]
    email: String,
    #[validate(required, current_password)]
    #[schema(value_type = String, format = Password)]
    password: Password,
}

/// Change the account's email address. Needs the current password.
#[utoipa::path(
    put,
    path = "/api/v1/account/email", operation_id = "updateEmail",
    tag = "account",
    request_body = UpdateEmail,
    responses((status = 200, body = AccountResource), (status = 422, description = "Taken email or wrong password"))
)]
pub async fn update(
    Authenticated(mut user): Authenticated<User>,
    input: ValidRequest<UpdateEmail>,
) -> laravel::Result<Json<AccountResource>> {
    let old = user.email.clone();
    if old != input.email {
        update!(user { email: &input.email }).await?;

        Activity::event("user:account.email-changed", input.request())
            .actor(&user)
            .subject(&user)
            .property("old", &old)
            .property("new", &user.email)
            .log()
            .await?;
    }

    Ok(Json(AccountResource::new(&user).await?))
}
