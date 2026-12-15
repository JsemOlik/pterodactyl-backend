use std::net::IpAddr;

use laravel::db;
use laravel::prelude::*;
use laravel::validation::invalid;
use serde::Serialize;
use utoipa::ToSchema;

use crate::models::{Allocation, Node};

/// Which allocations to delete: give `ids`, or an `ip` to delete all of its free allocations.
#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct DestroyAllocations {
    #[serde(default)]
    #[validate(max_items(1000))]
    ids: Vec<u64>,
    #[validate(ip)]
    ip: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct DeletedAllocations {
    pub deleted: u64,
}

/// Delete many allocations at once. By `ids`, nothing is deleted if a server uses any of them; by `ip`, the ones
/// servers use are kept.
#[utoipa::path(
    delete,
    path = "/api/v1/admin/nodes/{node}/allocations", operation_id = "deleteAllocations",
    tag = "admin",
    params(("node" = u64, Path)),
    request_body = DestroyAllocations,
    responses(
        (status = 200, body = DeletedAllocations),
        (status = 404),
        (status = 409, description = "A server uses one of the allocations"),
        (status = 422)
    )
)]
pub async fn destroy(node: Node, Valid(input): Valid<DestroyAllocations>) -> laravel::Result<Json<DeletedAllocations>> {
    let ip = input.ip.as_deref().and_then(|ip| ip.parse::<IpAddr>().ok());
    if ip.is_some() == !input.ids.is_empty() {
        invalid!(ids => "Give either the allocations' IDs or an IP.");
    }

    let deleted = db::transaction(async |_| {
        let mine = Allocation::node_id.eq(node.id);

        if let Some(ip) = ip {
            return Allocation::query()
                .filter(mine & Allocation::ip.eq(ip) & Allocation::server_id.is_null())
                .delete()
                .await;
        }

        let chosen = Allocation::id.is_in(input.ids.clone());
        let in_use = Allocation::query()
            .filter(mine.clone() & chosen.clone() & Allocation::server_id.is_not_null())
            .exists()
            .await?;
        if in_use {
            return Err(laravel::abort_with(409, "A server uses one of these allocations."));
        }

        Allocation::query().filter(mine & chosen).delete().await
    })
    .await?;

    Ok(Json(DeletedAllocations { deleted }))
}
