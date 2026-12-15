use std::net::IpAddr;

use laravel::db::{self, values};
use laravel::http::NoContent;
use laravel::model::update;
use laravel::pagination::Paginator;
use laravel::prelude::*;
use laravel::time::Timestamp;
use laravel::validation::invalid;
use serde::Serialize;
use utoipa::ToSchema;

use crate::models::{Allocation, ExpandError, MAX_ALLOCATIONS, Node};
use crate::openapi::Page;

pub mod batch;
pub mod ips;

#[derive(Serialize, ToSchema)]
pub struct AllocationResource {
    pub id: u64,
    #[schema(value_type = String)]
    pub ip: IpAddr,
    /// Shown to players instead of `ip`, like `play.example.com`.
    pub ip_alias: Option<String>,
    pub port: i32,
    /// The server using it, or `null` when it's free.
    pub server_id: Option<u64>,
    pub notes: Option<String>,
    #[schema(value_type = String, format = DateTime)]
    pub created_at: Timestamp,
}

impl From<Allocation> for AllocationResource {
    fn from(allocation: Allocation) -> Self {
        Self {
            id: allocation.id,
            ip: allocation.ip,
            ip_alias: allocation.ip_alias,
            port: allocation.port,
            server_id: allocation.server_id,
            notes: allocation.notes,
            created_at: allocation.created_at,
        }
    }
}

#[laravel::query]
pub struct AllocationFilters {
    #[validate(ip)]
    ip: Option<String>,
    port: Option<i32>,
    /// `true` for allocations a server uses, `false` for free ones.
    assigned: Option<bool>,
    /// Matches the alias or the notes.
    search: Option<String>,
    #[default = 50]
    #[validate(min_value(1), max_value(500))]
    per_page: u64,
}

/// A node's allocations, by IP and then port.
#[utoipa::path(
    get,
    path = "/api/v1/admin/nodes/{node}/allocations", operation_id = "listAllocations",
    tag = "admin",
    params(
        ("node" = u64, Path),
        ("ip" = Option<String>, Query),
        ("port" = Option<i32>, Query),
        ("assigned" = Option<bool>, Query, description = "`true` for allocations a server uses, `false` for free ones"),
        ("search" = Option<String>, Query, description = "Matches the alias or the notes"),
        ("page" = Option<u64>, Query, description = "Page number, from 1"),
        ("per_page" = Option<u64>, Query, description = "Allocations per page, 1 to 500 (default 50)"),
    ),
    responses((status = 200, body = Page<AllocationResource>), (status = 404))
)]
pub async fn index(
    node: Node,
    Query(filters): Query<AllocationFilters>,
) -> laravel::Result<Json<Paginator<AllocationResource>>> {
    let ip = filters.ip.as_deref().and_then(|ip| ip.parse::<IpAddr>().ok());
    let search = filters
        .search
        .as_deref()
        .map(str::trim)
        .filter(|search| !search.is_empty());

    let allocations = Allocation::query()
        .filter(Allocation::node_id.eq(node.id))
        .when_some(ip, |query, ip| query.filter(Allocation::ip.eq(ip)))
        .when_some(filters.port, |query, port| query.filter(Allocation::port.eq(port)))
        .when_some(filters.assigned, |query, assigned| {
            query.filter(if assigned {
                Allocation::server_id.is_not_null()
            } else {
                Allocation::server_id.is_null()
            })
        })
        .when_some(search, |query, search| {
            query.filter(Allocation::ip_alias.contains(search) | Allocation::notes.contains(search))
        })
        .order_by(Allocation::ip)
        .order_by(Allocation::port)
        .paginate(filters.per_page)
        .await?
        .map(AllocationResource::from);

    Ok(Json(allocations))
}

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct StoreAllocations {
    /// An IP address, or a CIDR block of at most /25 (IPv4) or /120 (IPv6).
    #[validate(required, max_length(64))]
    ip: String,
    /// Ports like `25565` and ranges like `25565-25575`, each above 1024. A range spans at most 1000 ports.
    #[validate(bail, required, max_items(100))]
    ports: Vec<String>,
    #[validate(max_length(255))]
    ip_alias: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct CreatedAllocations {
    /// How many were added. Allocations the node already had are skipped.
    pub created: u64,
}

/// Add allocations for every port on every address given.
#[utoipa::path(
    post,
    path = "/api/v1/admin/nodes/{node}/allocations", operation_id = "createAllocations",
    tag = "admin",
    params(("node" = u64, Path)),
    request_body = StoreAllocations,
    responses((status = 201, body = CreatedAllocations), (status = 404), (status = 422))
)]
pub async fn store(
    node: Node,
    Valid(input): Valid<StoreAllocations>,
) -> laravel::Result<(StatusCode, Json<CreatedAllocations>)> {
    let addresses = match Allocation::addresses(&input.ip) {
        Ok(addresses) => addresses,
        Err(ExpandError::Ip(message) | ExpandError::Ports(message)) => invalid!(ip => message),
    };
    let ports = match Allocation::ports(&input.ports) {
        Ok(ports) => ports,
        Err(ExpandError::Ip(message) | ExpandError::Ports(message)) => invalid!(ports => message),
    };
    let total = addresses.len() * ports.len();
    if total > MAX_ALLOCATIONS {
        invalid!(ports => format!("That's {total} allocations; add at most {MAX_ALLOCATIONS} at a time."));
    }

    let alias = input
        .ip_alias
        .as_deref()
        .map(str::trim)
        .filter(|alias| !alias.is_empty());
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

    let created = db::transaction(async |_| {
        let mut created = 0;
        for chunk in rows.chunks(1000) {
            created += db::table("allocations").insert_or_ignore(chunk.to_vec()).await?;
        }
        Ok(created)
    })
    .await?;

    Ok((StatusCode::CREATED, Json(CreatedAllocations { created })))
}

#[laravel::input(fills = Allocation)]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct UpdateAllocation {
    #[validate(max_length(255))]
    ip_alias: Option<String>,
    #[validate(max_length(256))]
    notes: Option<String>,
}

/// Change an allocation's alias and notes.
#[utoipa::path(
    put,
    path = "/api/v1/admin/nodes/{node}/allocations/{allocation}", operation_id = "updateAllocation",
    tag = "admin",
    params(("node" = u64, Path), ("allocation" = u64, Path)),
    request_body = UpdateAllocation,
    responses((status = 200, body = AllocationResource), (status = 404), (status = 422))
)]
pub async fn update(
    node: Node,
    mut allocation: Allocation,
    Valid(input): Valid<UpdateAllocation>,
) -> laravel::Result<Json<AllocationResource>> {
    belongs_to(&allocation, &node)?;
    let blank = |value: Option<String>| {
        value
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    };
    update!(allocation {
        ip_alias: blank(input.ip_alias),
        notes: blank(input.notes),
    })
    .await?;

    Ok(Json(AllocationResource::from(allocation)))
}

/// Delete a free allocation.
#[utoipa::path(
    delete,
    path = "/api/v1/admin/nodes/{node}/allocations/{allocation}", operation_id = "deleteAllocation",
    tag = "admin",
    params(("node" = u64, Path), ("allocation" = u64, Path)),
    responses((status = 204), (status = 404), (status = 409, description = "A server uses the allocation"))
)]
pub async fn destroy(node: Node, allocation: Allocation) -> laravel::Result<NoContent> {
    belongs_to(&allocation, &node)?;
    if allocation.server_id.is_some() {
        return Err(laravel::abort_with(409, "A server uses this allocation."));
    }

    Allocation::query()
        .filter(Allocation::id.eq(allocation.id))
        .delete()
        .await?;

    Ok(NoContent)
}

fn belongs_to(allocation: &Allocation, node: &Node) -> laravel::Result<()> {
    if allocation.node_id == node.id {
        Ok(())
    } else {
        Err(laravel::abort(404))
    }
}
