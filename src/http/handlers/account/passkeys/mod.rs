pub mod options;

use laravel::auth::Authenticated;
use laravel::db::Json as JsonColumn;
use laravel::http::NoContent;
use laravel::model::create;
use laravel::prelude::*;
use laravel::time::Timestamp;
use laravel::validation::{ValidRequest, invalid};
use serde::Serialize;
use utoipa::ToSchema;
use webauthn_rs::prelude::{PasskeyRegistration, RegisterPublicKeyCredential};

use crate::activity::Activity;
use crate::models::{Passkey, User};
use crate::passkeys;

#[derive(Serialize, ToSchema)]
pub struct PasskeyResource {
    pub id: u64,
    pub name: String,
    #[schema(value_type = String, format = DateTime)]
    pub created_at: Timestamp,
    #[schema(value_type = Option<String>, format = DateTime)]
    pub last_used_at: Option<Timestamp>,
}

impl From<Passkey> for PasskeyResource {
    fn from(passkey: Passkey) -> Self {
        Self {
            id: passkey.id,
            name: passkey.name,
            created_at: passkey.created_at,
            last_used_at: passkey.last_used_at,
        }
    }
}

/// The account's passkeys.
#[utoipa::path(get, path = "/api/v1/account/passkeys", operation_id = "listPasskeys", tag = "account", responses((status = 200, body = Vec<PasskeyResource>)))]
pub async fn index(Authenticated(user): Authenticated<User>) -> laravel::Result<Json<Vec<PasskeyResource>>> {
    let passkeys = Passkey::query()
        .filter(Passkey::user_id.eq(user.id))
        .order_by(Passkey::id)
        .get()
        .await?;

    Ok(Json(passkeys.into_iter().map(PasskeyResource::from).collect()))
}

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct StorePasskey {
    /// What the user calls it, like "MacBook" or "YubiKey".
    #[validate(required, max_length(191))]
    name: String,
    /// The new credential, as the browser's `PublicKeyCredential.toJSON()` gives it.
    #[validate(required)]
    #[schema(value_type = Object)]
    credential: serde_json::Value,
}

/// Finish adding a passkey, after `POST /api/v1/account/passkeys/options` in the same session.
#[utoipa::path(
    post,
    path = "/api/v1/account/passkeys", operation_id = "createPasskey",
    tag = "account",
    request_body = StorePasskey,
    responses((status = 201, body = PasskeyResource), (status = 422, description = "The passkey couldn't be verified"))
)]
pub async fn store(
    Authenticated(user): Authenticated<User>,
    input: ValidRequest<StorePasskey>,
) -> laravel::Result<(StatusCode, Json<PasskeyResource>)> {
    let Some(state) = passkeys::take::<PasskeyRegistration>(input.request(), passkeys::REGISTRATION)? else {
        invalid!(credential => "Adding the passkey took too long. Please try again.");
    };
    let Ok(response) = serde_json::from_value::<RegisterPublicKeyCredential>(input.credential.clone()) else {
        invalid!(credential => "That isn't a passkey the panel understands.");
    };
    let credential = match passkeys::relying_party()
        .await?
        .finish_passkey_registration(&response, &state)
    {
        Ok(credential) => credential,
        Err(error) => {
            tracing::info!(user = user.id, %error, "a passkey failed verification");
            invalid!(credential => "That passkey couldn't be verified. Please try again.");
        }
    };

    let credential_id = passkeys::credential_key(credential.cred_id());
    if Passkey::query()
        .filter(Passkey::credential_id.eq(&credential_id))
        .exists()
        .await?
    {
        invalid!(credential => "That passkey is already registered.");
    }

    let passkey = create!(Passkey {
        user_id: user.id,
        name: input.name.trim(),
        credential_id,
        credential: JsonColumn(credential),
        last_used_at: None,
    })
    .await?;

    Activity::event("user:passkey.create", input.request())
        .actor(&user)
        .subject(&user)
        .property("name", &passkey.name)
        .log()
        .await?;

    Ok((StatusCode::CREATED, Json(PasskeyResource::from(passkey))))
}

/// Remove a passkey. It stops working at once; the authenticator may still list it until the user deletes it there.
#[utoipa::path(
    delete,
    path = "/api/v1/account/passkeys/{id}", operation_id = "deletePasskey",
    tag = "account",
    params(("id" = u64, Path)),
    responses((status = 204), (status = 404))
)]
pub async fn destroy(
    Authenticated(user): Authenticated<User>,
    Params(id): Params<u64>,
    request: Request,
) -> laravel::Result<NoContent> {
    let passkey = Passkey::query()
        .filter(Passkey::id.eq(id) & Passkey::user_id.eq(user.id))
        .first_or_fail()
        .await?;
    Passkey::query().filter(Passkey::id.eq(passkey.id)).delete().await?;

    Activity::event("user:passkey.delete", &request)
        .actor(&user)
        .subject(&user)
        .property("name", &passkey.name)
        .log()
        .await?;

    Ok(NoContent)
}
