use laravel::auth::Authenticated;
use laravel::hash::Password;
use laravel::prelude::*;
use laravel::validation::ValidRequest;
use serde::Serialize;
use utoipa::ToSchema;

use crate::models::{Passkey, User};
use crate::passkeys;

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct StartPasskey {
    /// Adding a sign-in method needs the account's password, like turning on two-factor authentication does.
    #[validate(required, current_password)]
    #[schema(value_type = String, format = Password)]
    password: Password,
}

/// What the browser needs to create a passkey.
#[derive(Serialize, ToSchema)]
pub struct PasskeyCreationOptions {
    /// `PublicKeyCredentialCreationOptions` in JSON form, for `PublicKeyCredential.parseCreationOptionsFromJSON`.
    #[schema(value_type = Object)]
    pub public_key: serde_json::Value,
}

/// Start adding a passkey. The browser creates it with these options, then sends it to `POST /api/v1/account/passkeys`
/// within the same session.
#[utoipa::path(
    post,
    path = "/api/v1/account/passkeys/options", operation_id = "startPasskeyRegistration",
    tag = "account",
    request_body = StartPasskey,
    responses((status = 200, body = PasskeyCreationOptions), (status = 422, description = "Wrong password"))
)]
pub async fn store(
    Authenticated(user): Authenticated<User>,
    input: ValidRequest<StartPasskey>,
) -> laravel::Result<Json<PasskeyCreationOptions>> {
    let existing = Passkey::query()
        .filter(Passkey::user_id.eq(user.id))
        .get()
        .await?
        .into_iter()
        .map(|passkey| passkey.credential.0.cred_id().clone())
        .collect::<Vec<_>>();

    let (options, state) = passkeys::relying_party()
        .await?
        .start_passkey_registration(passkeys::user_handle(&user), &user.username, &user.name, Some(existing))
        .map_err(|error| laravel::abort_with(500, format!("Couldn't start adding a passkey: {error}")))?;

    passkeys::remember(input.request(), passkeys::REGISTRATION, state)?;

    // Passwordless sign-in finds the account from the passkey itself, so it must be discoverable.
    let mut public_key = serde_json::to_value(options.public_key)?;
    public_key["authenticatorSelection"]["residentKey"] = "required".into();
    public_key["authenticatorSelection"]["requireResidentKey"] = true.into();

    Ok(Json(PasskeyCreationOptions { public_key }))
}
