//! Passkeys (WebAuthn): the relying party, and the ceremony state kept in the session between its two requests.

use laravel::http::Request;
use laravel::model::update;
use serde::Serialize;
use serde::de::DeserializeOwned;
use url::Url;
use webauthn_rs::prelude::{
    AuthenticationResult, CredentialID, DiscoverableAuthentication, DiscoverableKey, PublicKeyCredential, Webauthn,
    WebauthnBuilder,
};

use crate::config::frontend::Frontend;
use crate::models::{Passkey, User};
use crate::settings::Settings;

pub const REGISTRATION: &str = "passkeys.registration";
pub const AUTHENTICATION: &str = "passkeys.authentication";

/// The panel as a WebAuthn relying party. Passkeys are bound to the SPA's origin, so they keep working only while
/// `FRONTEND_URL` (or `APP_URL`) stays on the same host.
pub async fn relying_party() -> laravel::Result<Webauthn> {
    let config = laravel::config();
    let origin = config
        .section::<Frontend>()
        .url
        .clone()
        .unwrap_or_else(|| config.app.url.clone());
    let origin = Url::parse(&origin)?;
    let Some(host) = origin.host_str() else {
        return Err(laravel::abort_with(
            500,
            "FRONTEND_URL has no host, so passkeys can't be used.",
        ));
    };
    let name = Settings::load().await?.name().to_owned();

    WebauthnBuilder::new(host, &origin)
        .and_then(|builder| builder.rp_name(&name).build())
        .map_err(|error| laravel::abort_with(500, format!("Passkeys aren't configured correctly: {error}")))
}

/// How a credential ID is stored and looked up.
pub fn credential_key(id: &CredentialID) -> String {
    hex::encode(id)
}

/// The ID authenticators store for the user, and hand back on a passwordless sign-in.
pub fn user_handle(user: &User) -> webauthn_rs::prelude::Uuid {
    webauthn_rs::prelude::Uuid::from_bytes(*user.uuid.as_bytes())
}

pub fn remember<T: Serialize>(request: &Request, key: &str, state: T) -> laravel::Result<()> {
    request.session()?.put(key, state);
    Ok(())
}

/// The ceremony's state, taken out of the session so a challenge is only ever answered once.
pub fn take<T: DeserializeOwned>(request: &Request, key: &str) -> laravel::Result<Option<T>> {
    let session = request.session()?;
    let state = session.get(key);
    session.forget(key);
    Ok(state)
}

/// Checks a passkey's answer to the challenge in the session, and finds whose passkey it is. `None` when it doesn't
/// verify, or no challenge is waiting; the challenge is used up either way.
pub async fn verify(request: &Request, response: &serde_json::Value) -> laravel::Result<Option<(User, Passkey)>> {
    let Some(state) = take::<DiscoverableAuthentication>(request, AUTHENTICATION)? else {
        return Ok(None);
    };
    let Ok(response) = serde_json::from_value::<PublicKeyCredential>(response.clone()) else {
        return Ok(None);
    };
    let relying_party = relying_party().await?;
    let Ok((handle, credential_id)) = relying_party.identify_discoverable_authentication(&response) else {
        return Ok(None);
    };

    let user = User::query()
        .filter(User::uuid.eq(laravel::str::Uuid::from_bytes(*handle.as_bytes())))
        .first()
        .await?;
    let Some(user) = user else { return Ok(None) };
    let passkey = Passkey::query()
        .filter(Passkey::user_id.eq(user.id) & Passkey::credential_id.eq(hex::encode(credential_id)))
        .first()
        .await?;
    let Some(passkey) = passkey else { return Ok(None) };

    let key = DiscoverableKey::from(&passkey.credential.0);
    // The `_v2` variant needs the `danger-credential-internals` feature; this one verifies the same way.
    #[allow(deprecated)]
    let result = relying_party.finish_discoverable_authentication(&response, state, &[key]);
    match result {
        Ok(result) => {
            let passkey = used(passkey, &result).await?;
            Ok(Some((user, passkey)))
        }
        Err(error) => {
            tracing::info!(user = user.id, %error, "a passkey sign-in failed verification");
            Ok(None)
        }
    }
}

/// Records a successful use: the signature counter the authenticator reported, and when.
async fn used(mut passkey: Passkey, result: &AuthenticationResult) -> laravel::Result<Passkey> {
    let mut credential = passkey.credential.0.clone();
    credential.update_credential(result);
    update!(passkey {
        credential: laravel::db::Json(credential),
        last_used_at: laravel::now()
    })
    .await?;
    Ok(passkey)
}
