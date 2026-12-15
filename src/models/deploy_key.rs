use laravel::model::{create, model};
use laravel::time::{Timestamp, ToSpan};
use sha2::{Digest, Sha256};

use crate::models::{Node, User};

/// A short-lived key that lets `wings configure` fetch one node's configuration.
#[model]
pub struct DeployKey {
    pub id: u64,
    pub node_id: u64,
    pub user_id: u64,
    pub identifier: String,
    #[serde(skip)]
    pub token_hash: String,
    pub expires_at: Timestamp,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

const PREFIX: &str = "ptdk_";
const IDENTIFIER_LENGTH: usize = 16;
const SECRET_LENGTH: usize = 32;
/// Long enough to copy the command to the node and run it.
const LIFETIME_MINUTES: i64 = 60;

impl DeployKey {
    /// Creates a key for the node and returns it with its token, which is only ever shown once.
    pub async fn issue(node: &Node, user: &User) -> laravel::Result<(Self, String)> {
        let identifier = format!("{PREFIX}{}", laravel::str::random(IDENTIFIER_LENGTH - PREFIX.len()));
        let secret = laravel::str::random(SECRET_LENGTH);

        let key = create!(DeployKey {
            node_id: node.id,
            user_id: user.id,
            identifier: &identifier,
            token_hash: hash(&secret),
            expires_at: laravel::now().checked_add(LIFETIME_MINUTES.minutes())?,
        })
        .await?;

        Ok((key, format!("{identifier}{secret}")))
    }

    /// The unexpired key a bearer token belongs to.
    pub async fn find_by_token(token: &str) -> laravel::Result<Option<Self>> {
        if token.len() != IDENTIFIER_LENGTH + SECRET_LENGTH || !token.starts_with(PREFIX) || !token.is_ascii() {
            return Ok(None);
        }
        let (identifier, secret) = token.split_at(IDENTIFIER_LENGTH);

        let key = Self::first_where(Self::identifier.eq(identifier)).await?;
        Ok(key.filter(|key| key.token_hash == hash(secret) && key.expires_at > laravel::now().timestamp()))
    }
}

fn hash(secret: &str) -> String {
    hex::encode(Sha256::digest(secret))
}
