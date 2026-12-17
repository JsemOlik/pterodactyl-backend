use std::net::IpAddr;

use ipnet::IpNet;
use laravel::db::Json;
use laravel::model::model;
use laravel::time::Timestamp;
use sha2::{Digest, Sha256};

/// A personal access token for the account API.
#[model]
pub struct ApiKey {
    pub id: u64,
    pub user_id: u64,
    pub identifier: String,
    #[serde(skip)]
    pub token_hash: String,
    pub description: String,
    pub allowed_ips: Json<Vec<String>>,
    pub last_used_at: Option<Timestamp>,
    pub expires_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// Account keys start with this, as they did in the old panel, so secret scanners still recognize them.
pub const PREFIX: &str = "ptlc_";
const IDENTIFIER_LENGTH: usize = 16;
const SECRET_LENGTH: usize = 32;

/// A freshly generated key. The full token is only ever shown once.
pub struct NewToken {
    pub identifier: String,
    pub token_hash: String,
    pub token: String,
}

impl ApiKey {
    pub fn generate() -> NewToken {
        let identifier = format!("{PREFIX}{}", laravel::str::random(IDENTIFIER_LENGTH - PREFIX.len()));
        let secret = laravel::str::random(SECRET_LENGTH);

        NewToken {
            token: format!("{identifier}{secret}"),
            token_hash: hash(&secret),
            identifier,
        }
    }

    /// The unexpired key a bearer token belongs to.
    pub async fn find_by_token(token: &str) -> laravel::Result<Option<Self>> {
        if token.len() != IDENTIFIER_LENGTH + SECRET_LENGTH || !token.starts_with(PREFIX) || !token.is_ascii() {
            return Ok(None);
        }
        let (identifier, secret) = token.split_at(IDENTIFIER_LENGTH);

        let key = Self::first_where(Self::identifier.eq(identifier)).await?;
        Ok(key.filter(|key| key.token_hash == hash(secret) && !key.is_expired()))
    }

    pub fn is_expired(&self) -> bool {
        self.expires_at
            .is_some_and(|expires_at| expires_at <= laravel::now().timestamp())
    }

    pub fn allows(&self, ip: IpAddr) -> bool {
        self.allowed_ips.is_empty()
            || self
                .allowed_ips
                .iter()
                .filter_map(|range| parse_range(range))
                .any(|range| range.contains(&ip))
    }
}

/// An IP address or CIDR range, as users type them into the allowlist.
pub fn parse_range(input: &str) -> Option<IpNet> {
    let input = input.trim();
    input
        .parse::<IpNet>()
        .ok()
        .or_else(|| input.parse::<IpAddr>().ok().map(IpNet::from))
}

/// How a key's secret, the part after its identifier, is stored.
pub fn hash(secret: &str) -> String {
    hex::encode(Sha256::digest(secret))
}
