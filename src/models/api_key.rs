use std::net::IpAddr;

use ipnet::IpNet;
use laravel::db::Json;
use laravel::model::model;
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use utoipa::ToSchema;

/// A bearer token: an account key acting as its owner, or an application key for `/api/application`.
#[model]
pub struct ApiKey {
    pub id: u64,
    pub user_id: u64,
    #[default]
    pub kind: KeyKind,
    pub identifier: String,
    #[serde(skip)]
    pub token_hash: String,
    pub description: String,
    pub allowed_ips: Json<Vec<String>>,
    /// What an application key may do. Account keys ignore it.
    #[default]
    pub scopes: Json<Scopes>,
    pub last_used_at: Option<Timestamp>,
    pub expires_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Enum, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum KeyKind {
    #[default]
    Account,
    Application,
}

impl KeyKind {
    /// Keys start with these, as they did in the old panel, so secret scanners still recognize them.
    pub const fn prefix(self) -> &'static str {
        match self {
            Self::Account => "ptlc_",
            Self::Application => "ptla_",
        }
    }
}

/// How far an application key reaches into one kind of resource.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Enum, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum Access {
    #[default]
    None,
    Read,
    /// Reading and changing.
    Write,
}

/// An application key's access to each resource of `/api/application`, named as the old panel named them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(default)]
pub struct Scopes {
    pub servers: Access,
    pub nodes: Access,
    pub allocations: Access,
    pub users: Access,
    pub locations: Access,
    pub eggs: Access,
    pub database_hosts: Access,
    pub server_databases: Access,
}

/// The resources a key's scopes cover.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resource {
    Servers,
    Nodes,
    Allocations,
    Users,
    Locations,
    Eggs,
    DatabaseHosts,
    ServerDatabases,
}

impl Resource {
    pub const ALL: [Resource; 8] = [
        Resource::Servers,
        Resource::Nodes,
        Resource::Allocations,
        Resource::Users,
        Resource::Locations,
        Resource::Eggs,
        Resource::DatabaseHosts,
        Resource::ServerDatabases,
    ];
}

impl Scopes {
    pub fn full() -> Self {
        Self {
            servers: Access::Write,
            nodes: Access::Write,
            allocations: Access::Write,
            users: Access::Write,
            locations: Access::Write,
            eggs: Access::Write,
            database_hosts: Access::Write,
            server_databases: Access::Write,
        }
    }

    pub fn get(&self, resource: Resource) -> Access {
        match resource {
            Resource::Servers => self.servers,
            Resource::Nodes => self.nodes,
            Resource::Allocations => self.allocations,
            Resource::Users => self.users,
            Resource::Locations => self.locations,
            Resource::Eggs => self.eggs,
            Resource::DatabaseHosts => self.database_hosts,
            Resource::ServerDatabases => self.server_databases,
        }
    }

    pub fn allows(&self, resource: Resource, access: Access) -> bool {
        self.get(resource) >= access
    }
}
const IDENTIFIER_LENGTH: usize = 16;
const SECRET_LENGTH: usize = 32;

/// A freshly generated key. The full token is only ever shown once.
pub struct NewToken {
    pub identifier: String,
    pub token_hash: String,
    pub token: String,
}

impl ApiKey {
    pub fn generate(kind: KeyKind) -> NewToken {
        let prefix = kind.prefix();
        let identifier = format!("{prefix}{}", laravel::str::random(IDENTIFIER_LENGTH - prefix.len()));
        let secret = laravel::str::random(SECRET_LENGTH);

        NewToken {
            token: format!("{identifier}{secret}"),
            token_hash: hash(&secret),
            identifier,
        }
    }

    /// The unexpired key of either kind a bearer token belongs to.
    pub async fn find_by_token(token: &str) -> laravel::Result<Option<Self>> {
        let Some(kind) = [KeyKind::Account, KeyKind::Application]
            .into_iter()
            .find(|kind| token.starts_with(kind.prefix()))
        else {
            return Ok(None);
        };
        if token.len() != IDENTIFIER_LENGTH + SECRET_LENGTH || !token.is_ascii() {
            return Ok(None);
        }
        let (identifier, secret) = token.split_at(IDENTIFIER_LENGTH);

        let key = Self::first_where(Self::identifier.eq(identifier) & Self::kind.eq(kind)).await?;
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
