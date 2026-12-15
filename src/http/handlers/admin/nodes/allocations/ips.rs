use std::net::IpAddr;

use laravel::prelude::*;

use crate::models::{Allocation, Node};

/// The distinct IPs a node has allocations on.
#[utoipa::path(
    get,
    path = "/api/v1/admin/nodes/{node}/allocations/ips", operation_id = "listAllocationIps",
    tag = "admin",
    params(("node" = u64, Path)),
    responses((status = 200, body = Vec<String>), (status = 404))
)]
pub async fn index(node: Node) -> laravel::Result<Json<Vec<String>>> {
    let ips: Vec<IpAddr> = Allocation::query()
        .filter(Allocation::node_id.eq(node.id))
        .select_column(Allocation::ip)
        .distinct()
        .order_by(Allocation::ip)
        .pluck(Allocation::ip)
        .await?;

    Ok(Json(ips.iter().map(ToString::to_string).collect()))
}
