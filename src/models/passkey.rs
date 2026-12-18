use laravel::db::Json;
use laravel::model::model;
use laravel::time::Timestamp;

/// A passkey the user signs in with, without a password, or uses in place of a TOTP code.
#[model]
pub struct Passkey {
    pub id: u64,
    pub user_id: u64,
    pub name: String,
    pub credential_id: String,
    #[serde(skip)]
    pub credential: Json<webauthn_rs::prelude::Passkey>,
    pub last_used_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}
