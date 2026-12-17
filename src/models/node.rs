use laravel::crypt::Encrypted;
use laravel::model::{BelongsTo, BelongsToMany, Faker, HasMany, IntoCreate, create, factory, model};
use laravel::prelude::*;
use laravel::str::Uuid;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use laravel::validation::invalid;
use url::Host;

use crate::models::{Allocation, Location, Mount, Server};
use crate::wings;

pub const DEFAULT_DAEMON_BASE: &str = "/var/lib/pterodactyl/volumes";
const TOKEN_ID_LENGTH: usize = 16;
const TOKEN_LENGTH: usize = 64;

/// How the panel and browsers reach Wings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum Scheme {
    Http,
    Https,
}

/// A machine running Wings.
#[model]
pub struct Node {
    pub id: u64,
    pub uuid: Uuid,
    pub location_id: u64,
    pub name: String,
    pub description: Option<String>,
    /// Whether automatic deployment may place servers here.
    #[default]
    pub public: bool,
    pub fqdn: String,
    #[default]
    pub scheme: Scheme,
    /// Wings sits behind a proxy that terminates TLS, so it serves plain HTTP itself.
    #[default]
    pub behind_proxy: bool,
    #[default]
    pub maintenance_mode: bool,
    pub memory: u64,
    #[default]
    pub memory_overallocate: i32,
    pub disk: u64,
    #[default]
    pub disk_overallocate: i32,
    #[default]
    pub upload_size: i32,
    pub daemon_token_id: String,
    #[serde(skip)]
    pub daemon_token: Encrypted<String>,
    #[default]
    pub daemon_listen: i32,
    #[default]
    pub daemon_sftp: i32,
    #[default]
    pub daemon_base: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    #[belongs_to]
    pub location: BelongsTo<Location>,
    #[has_many]
    pub allocations: HasMany<Allocation>,
    #[has_many]
    pub servers: HasMany<Server>,
    #[belongs_to_many]
    pub mounts: BelongsToMany<Mount>,
}

/// Whether `wanted` more fits in `capacity` plus `overallocate` percent of it. -1 means no limit.
fn fits(capacity: u64, overallocate: i32, used: u64, wanted: u64) -> bool {
    let Ok(percent) = u64::try_from(overallocate) else {
        return true;
    };
    used.saturating_add(wanted) <= capacity.saturating_mul(100 + percent) / 100
}

/// A node's address, lowercased, once it's checked to be one Wings can be reached at.
pub fn checked_fqdn(fqdn: &str, scheme: Scheme, behind_proxy: bool) -> laravel::Result<String> {
    let fqdn = fqdn.trim().to_lowercase();

    match Host::parse(&fqdn) {
        Err(_) => invalid!(fqdn => "Enter a domain name or an IP address, without a scheme or port."),
        Ok(Host::Ipv4(_) | Host::Ipv6(_)) if scheme == Scheme::Https && !behind_proxy => {
            invalid!(fqdn => "HTTPS needs a domain name: certificates aren't issued for IP addresses.")
        }
        Ok(_) => Ok(fqdn),
    }
}

/// A fresh `(token_id, token)` pair for Wings.
pub fn daemon_token() -> (String, String) {
    (
        laravel::str::random(TOKEN_ID_LENGTH),
        laravel::str::random(TOKEN_LENGTH),
    )
}

impl Node {
    /// Nodes automatic deployment may place a server of this size on: public, not in maintenance, in one of the
    /// locations (any, when none are given), and with the memory and disk left for it.
    pub async fn viable(memory: u64, disk: u64, location_ids: &[u64]) -> laravel::Result<Vec<Self>> {
        let nodes = Self::query()
            .filter(Self::public.eq(true) & Self::maintenance_mode.eq(false))
            .when(!location_ids.is_empty(), |query| {
                query.filter(Self::location_id.is_in(location_ids.to_vec()))
            })
            .with_sum(Self::servers, Server::memory)
            .with_sum(Self::servers, Server::disk)
            .get()
            .await?;

        Ok(nodes
            .into_iter()
            .filter(|node| {
                let used_memory = u64::try_from(node.servers.sum(Server::memory)).unwrap_or(0);
                let used_disk = u64::try_from(node.servers.sum(Server::disk)).unwrap_or(0);
                fits(node.memory, node.memory_overallocate, used_memory, memory)
                    && fits(node.disk, node.disk_overallocate, used_disk, disk)
            })
            .collect())
    }

    /// Whether the node has the memory and disk left for a server this big, as automatic deployment counts it.
    pub async fn has_room(&self, memory: u64, disk: u64) -> laravel::Result<bool> {
        let node = Self::query()
            .filter(Self::id.eq(self.id))
            .with_sum(Self::servers, Server::memory)
            .with_sum(Self::servers, Server::disk)
            .first_or_fail()
            .await?;
        let used_memory = u64::try_from(node.servers.sum(Server::memory)).unwrap_or(0);
        let used_disk = u64::try_from(node.servers.sum(Server::disk)).unwrap_or(0);

        Ok(fits(node.memory, node.memory_overallocate, used_memory, memory)
            && fits(node.disk, node.disk_overallocate, used_disk, disk))
    }

    /// Sends Wings its new configuration, reaching it where it listened before the change (`previous`) but at
    /// the new address, which may be the fix for a wrong one. Whether Wings took it: the change is saved either
    /// way, and Wings picks it up once its `config.yml` is updated and it's restarted.
    pub async fn push_configuration(&self, previous: &Node) -> laravel::Result<bool> {
        let mut reach = previous.clone();
        reach.fqdn.clone_from(&self.fqdn);
        let configuration = self.configuration(&laravel::config().app.url).await?;

        match wings::update_configuration(&reach, &configuration).await {
            Ok(()) => Ok(true),
            Err(error) => {
                tracing::warn!(node = self.id, %error, "couldn't send the new configuration to Wings");
                Ok(false)
            }
        }
    }

    /// Where the panel reaches Wings' HTTP API, like `https://node1.example.com:8080`.
    pub fn connection_address(&self) -> String {
        let scheme = match self.scheme {
            Scheme::Http => "http",
            Scheme::Https => "https",
        };

        format!("{scheme}://{}:{}", self.fqdn, self.daemon_listen)
    }

    /// The node's part of Wings' `config.yml`, with the sources of the mounts on this node. Wings keeps every
    /// other setting it already has.
    pub async fn configuration(&self, panel_url: &str) -> laravel::Result<Configuration> {
        let mut allowed_mounts: Vec<String> = self
            .mounts()
            .get()
            .await?
            .into_iter()
            .map(|mount| mount.source)
            .collect();
        allowed_mounts.sort();
        allowed_mounts.dedup();
        let fqdn = self.fqdn.to_lowercase();

        Ok(Configuration {
            debug: false,
            uuid: self.uuid,
            token_id: self.daemon_token_id.clone(),
            token: self.daemon_token.to_string(),
            api: ApiConfiguration {
                host: "0.0.0.0".into(),
                port: self.daemon_listen,
                ssl: SslConfiguration {
                    enabled: !self.behind_proxy && self.scheme == Scheme::Https,
                    cert: format!("/etc/letsencrypt/live/{fqdn}/fullchain.pem"),
                    key: format!("/etc/letsencrypt/live/{fqdn}/privkey.pem"),
                },
                upload_limit: self.upload_size,
            },
            system: SystemConfiguration {
                data: self.daemon_base.clone(),
                sftp: SftpConfiguration {
                    bind_port: self.daemon_sftp,
                },
            },
            allowed_mounts,
            remote: panel_url.trim_end_matches('/').to_owned(),
        })
    }
}

/// The settings the panel owns in Wings' `config.yml`, in Wings' own key names.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Configuration {
    pub debug: bool,
    #[schema(value_type = String, format = Uuid)]
    pub uuid: Uuid,
    pub token_id: String,
    pub token: String,
    pub api: ApiConfiguration,
    pub system: SystemConfiguration,
    pub allowed_mounts: Vec<String>,
    /// The panel's URL, which Wings calls back on.
    pub remote: String,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ApiConfiguration {
    pub host: String,
    pub port: i32,
    pub ssl: SslConfiguration,
    /// Megabytes.
    pub upload_limit: i32,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct SslConfiguration {
    pub enabled: bool,
    pub cert: String,
    pub key: String,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct SystemConfiguration {
    pub data: String,
    pub sftp: SftpConfiguration,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct SftpConfiguration {
    pub bind_port: i32,
}

#[factory(Node)]
pub struct NodeFactory;

impl NodeFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<Node> {
        let (token_id, token) = daemon_token();

        create!(Node {
            uuid: laravel::str::uuid(),
            location: Location::factory(),
            name: format!("node-{}", fake.unique().number(1..=1_000_000)),
            fqdn: format!("node{}.example.com", fake.unique().number(1..=1_000_000)),
            memory: 16_384u64,
            disk: 102_400u64,
            daemon_token_id: token_id,
            daemon_token: token,
        })
    }
}

/// Wings signs in as its node, with `Authorization: Bearer <token_id>.<token>`.
impl laravel::auth::Authenticatable for Node {
    type Id = u64;

    fn auth_id(&self) -> u64 {
        self.id
    }

    fn auth_password(&self) -> Option<&laravel::hash::PasswordHash> {
        None
    }

    fn remember_token(&self) -> Option<&str> {
        None
    }
}
