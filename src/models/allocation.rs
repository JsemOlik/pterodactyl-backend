use std::collections::BTreeSet;
use std::net::IpAddr;

use ipnet::IpNet;
use laravel::db::{self, values};
use laravel::model::{BelongsTo, Faker, IntoCreate, create, factory, model};
use laravel::time::Timestamp;
use laravel::validation::invalid;

use crate::models::Node;

/// Ports at or below this are left to the system.
const LOWEST_PORT: u16 = 1025;
/// The most ports one range may span.
const MAX_RANGE: usize = 1000;
/// The most allocations one request may create.
pub const MAX_ALLOCATIONS: usize = 5000;

/// An IP and port on a node that a server can listen on.
#[model]
pub struct Allocation {
    pub id: u64,
    pub node_id: u64,
    pub ip: IpAddr,
    pub ip_alias: Option<String>,
    pub port: i32,
    /// The server using it, if any.
    pub server_id: Option<u64>,
    pub notes: Option<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    #[belongs_to]
    pub node: BelongsTo<Node>,
}

/// Why a set of addresses or ports was refused.
#[derive(Debug, PartialEq, Eq)]
pub enum ExpandError {
    Ip(String),
    Ports(String),
}

impl Allocation {
    /// Adds an allocation on `node` for every port in `ports` on every address in `ip`, skipping those it already
    /// has. Returns how many were added; refuses bad addresses or ports with errors on `ip` and `ports`.
    pub async fn add(node: &Node, ip: &str, ports: &[String], alias: Option<&str>) -> laravel::Result<u64> {
        let addresses = match Self::addresses(ip) {
            Ok(addresses) => addresses,
            Err(ExpandError::Ip(message) | ExpandError::Ports(message)) => invalid!(ip => message),
        };
        let ports = match Self::ports(ports) {
            Ok(ports) => ports,
            Err(ExpandError::Ip(message) | ExpandError::Ports(message)) => invalid!(ports => message),
        };
        let total = addresses.len() * ports.len();
        if total > MAX_ALLOCATIONS {
            invalid!(ports => format!("That's {total} allocations; add at most {MAX_ALLOCATIONS} at a time."));
        }

        let alias = alias.map(str::trim).filter(|alias| !alias.is_empty());
        let now = Timestamp::now();
        let rows: Vec<_> = addresses
            .iter()
            .flat_map(|ip| ports.iter().map(move |port| (ip, port)))
            .map(|(ip, port)| {
                values! {
                    node_id: node.id,
                    ip: ip.to_string(),
                    ip_alias: alias,
                    port: i32::from(*port),
                    created_at: now,
                    updated_at: now,
                }
            })
            .collect();

        db::transaction(async |_| {
            let mut created = 0;
            for chunk in rows.chunks(1000) {
                created += db::table("allocations").insert_or_ignore(chunk.to_vec()).await?;
            }
            Ok(created)
        })
        .await
    }

    /// The addresses in `ip`: one IP, or a small CIDR block (at most /25 for IPv4 and /120 for IPv6).
    pub fn addresses(ip: &str) -> Result<Vec<IpAddr>, ExpandError> {
        let ip = ip.trim();
        if let Ok(address) = ip.parse::<IpAddr>() {
            return Ok(vec![address]);
        }

        let network: IpNet = ip
            .parse()
            .map_err(|_| ExpandError::Ip("Enter an IP address or a CIDR block, like 10.0.0.0/29.".into()))?;
        let smallest = match network {
            IpNet::V4(_) => 25,
            IpNet::V6(_) => 120,
        };
        if network.prefix_len() < smallest {
            return Err(ExpandError::Ip(format!("CIDR blocks can be at most /{smallest}.")));
        }

        Ok(network.hosts().collect())
    }

    /// The ports in `specs`, each a port like `25565` or a range like `25565-25575`, without duplicates.
    pub fn ports(specs: &[String]) -> Result<Vec<u16>, ExpandError> {
        let mut ports = BTreeSet::new();

        for spec in specs {
            let spec = spec.trim();
            let (start, end) = match spec.split_once('-') {
                Some((start, end)) => (port(start, spec)?, port(end, spec)?),
                None => {
                    let port = port(spec, spec)?;
                    (port, port)
                }
            };
            if start > end {
                return Err(ExpandError::Ports(format!("{spec} ends before it starts.")));
            }
            if usize::from(end - start) >= MAX_RANGE {
                return Err(ExpandError::Ports(format!(
                    "A range can span at most {MAX_RANGE} ports."
                )));
            }
            ports.extend(start..=end);
        }

        Ok(ports.into_iter().collect())
    }
}

fn port(input: &str, spec: &str) -> Result<u16, ExpandError> {
    match input.trim().parse::<u16>() {
        Ok(port) if port >= LOWEST_PORT => Ok(port),
        _ => Err(ExpandError::Ports(format!(
            "{spec} isn't a port from {LOWEST_PORT} to 65535, or a range of them."
        ))),
    }
}

#[factory(Allocation)]
pub struct AllocationFactory;

impl AllocationFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<Allocation> {
        create!(Allocation {
            node: Node::factory(),
            ip: IpAddr::from([192, 0, 2, 10]),
            port: fake.unique().number(1025..=65535),
        })
    }
}
