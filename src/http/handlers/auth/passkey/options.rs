use laravel::prelude::*;
use serde::Serialize;
use utoipa::ToSchema;

use crate::passkeys;

/// What the browser needs to sign in with a passkey.
#[derive(Serialize, ToSchema)]
pub struct PasskeyRequestOptions {
    /// `PublicKeyCredentialRequestOptions` in JSON form, for `PublicKeyCredential.parseRequestOptionsFromJSON`.
    #[schema(value_type = Object)]
    pub public_key: serde_json::Value,
}

/// Start signing in with a passkey. Any of the site's passkeys may answer, so no username is needed. The answer goes
/// to `POST /api/v1/auth/login/passkey`, or to the two-factor checkpoint, within the same session.
#[utoipa::path(
    post,
    path = "/api/v1/auth/login/passkey/options", operation_id = "startPasskeyLogin",
    tag = "auth",
    responses((status = 200, body = PasskeyRequestOptions))
)]
pub async fn store(request: Request) -> laravel::Result<Json<PasskeyRequestOptions>> {
    let (options, state) = passkeys::relying_party()
        .await?
        .start_discoverable_authentication()
        .map_err(|error| laravel::abort_with(500, format!("Couldn't start a passkey sign-in: {error}")))?;
    passkeys::remember(&request, passkeys::AUTHENTICATION, state)?;

    Ok(Json(PasskeyRequestOptions {
        public_key: serde_json::to_value(options.public_key)?,
    }))
}
