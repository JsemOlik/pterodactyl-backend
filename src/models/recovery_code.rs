use laravel::model::model;
use laravel::time::Timestamp;

/// A single-use code that stands in for a TOTP code when the user has lost their authenticator.
#[model]
pub struct RecoveryCode {
    pub id: u64,
    pub user_id: u64,
    #[serde(skip)]
    pub code_hash: String,
    pub used_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}
