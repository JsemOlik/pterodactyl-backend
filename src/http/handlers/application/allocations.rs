use std::net::IpAddr;

use laravel::auth::Authenticated;
use laravel::http::NoContent;
use laravel::prelude::*;
use laravel::validation::ValidatesRequest;
use serde_json::Value;

use crate::http::fractal::errors::api_error;
use crate::http::fractal::{Fractal, may_write, page, per_page, transformers};
use crate::http::guards::ApplicationCaller;
use crate::models::{Access, Allocation, Node, Resource};

#[laravel::input]
#[derive(Default)]
pub struct AllocationFilter {
    ip: Option<String>,
    port: Option<String>,
    ip_alias: Option<String>,
    /// A server's ID; empty or anything else finds the unassigned allocations.
    server_id: Option<String>,
}

#[laravel::query]
pub struct AllocationQuery {
    include: Option<String>,
    filter: Option<AllocationFilter>,
    per_page: Option<String>,
}

pub async fn index(
    Authenticated(caller): Authenticated<ApplicationCaller>,
    node: Node,
    Query(query): Query<AllocationQuery>,
    request: Request,
) -> laravel::Result<Json<Value>> {
    caller.authorize(Resource::Allocations, Access::Read)?;
    let filter = query.filter.unwrap_or_default();
    // `filter[server_id]=` arrives as nothing at all, so look for the key itself.
    let wants_server = filter.server_id.is_some()
        || request.uri().query().is_some_and(|query| {
            query.split('&').any(|pair| {
                pair.split('=')
                    .next()
                    .is_some_and(|key| key == "filter[server_id]" || key == "filter%5Bserver_id%5D")
            })
        });

    let allocations = Allocation::query()
        .filter(Allocation::node_id.eq(node.id))
        .when_some(filter.ip.as_deref(), |query, ip| match ip.trim().parse::<IpAddr>() {
            Ok(ip) => query.filter(Allocation::ip.eq(ip)),
            Err(_) => query.filter(Allocation::id.eq(0)),
        })
        .when_some(filter.port.as_deref(), |query, port| match port.trim().parse::<i32>() {
            Ok(port) => query.filter(Allocation::port.eq(port)),
            Err(_) => query.filter(Allocation::id.eq(0)),
        })
        .when_some(filter.ip_alias.as_deref(), |query, alias| {
            query.filter(Allocation::ip_alias.contains(alias))
        })
        .when(wants_server, |query| {
            match filter
                .server_id
                .as_deref()
                .and_then(|id| id.trim().parse::<u64>().ok())
                .filter(|id| *id > 0)
            {
                Some(server) => query.filter(Allocation::server_id.eq(server)),
                None => query.filter(Allocation::server_id.is_null()),
            }
        })
        .order_by(Allocation::id)
        .paginate(per_page(query.per_page.as_deref())?)
        .await?;

    let fractal = Fractal::new(caller, query.include.as_deref());
    let items = transformers::allocations(&fractal, "", allocations.items().to_vec()).await?;
    Ok(Json(page(&allocations, items)))
}

#[laravel::input]
pub struct StoreAllocations {
    /// An IP address, or a CIDR block of at most /25 (IPv4) or /120 (IPv6).
    #[validate(required, max_length(64))]
    ip: String,
    #[validate(max_length(191))]
    alias: Option<String>,
    /// Ports like `25565` and ranges like `25565-25575`.
    #[validate(bail, required, max_items(100))]
    ports: Vec<Value>,
}

impl ValidatesRequest for StoreAllocations {
    async fn authorize(request: &Request) -> laravel::Result<bool> {
        may_write(request, Resource::Allocations).await
    }
}

/// Add allocations for every port on every address given. Ones the node already has are skipped.
pub async fn store(node: Node, Valid(input): Valid<StoreAllocations>) -> laravel::Result<NoContent> {
    // The old panel took ports as numbers or as text.
    let ports: Vec<String> = input
        .ports
        .iter()
        .map(|port| match port {
            Value::String(port) => port.clone(),
            other => other.to_string(),
        })
        .collect();
    Allocation::add(&node, &input.ip, &ports, input.alias.as_deref()).await?;

    Ok(NoContent)
}

pub async fn destroy(
    Authenticated(caller): Authenticated<ApplicationCaller>,
    node: Node,
    allocation: Allocation,
) -> laravel::Result<NoContent> {
    caller.authorize(Resource::Allocations, Access::Write)?;
    if allocation.node_id != node.id {
        return Err(laravel::abort(404));
    }
    if allocation.server_id.is_some() {
        return Err(api_error(
            "ServerUsingAllocationException",
            StatusCode::BAD_REQUEST,
            "A server is currently assigned to this allocation. An allocation can only be deleted if no server is currently assigned.",
        ));
    }
    Allocation::query()
        .filter(Allocation::id.eq(allocation.id))
        .delete()
        .await?;

    Ok(NoContent)
}
