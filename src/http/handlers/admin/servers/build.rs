use laravel::db;
use laravel::model::update;
use laravel::prelude::*;
use laravel::validation::invalid;
use utoipa::ToSchema;

use super::{UpdatedServer, synced};
use crate::models::{Allocation, Server};
use crate::servers::free_allocations;

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct UpdateBuild {
    /// MiB; 0 is unlimited.
    #[validate(required)]
    memory: u64,
    /// MiB; -1 is unlimited.
    #[validate(required, min_value(-1))]
    swap: i64,
    /// MiB; 0 is unlimited.
    #[validate(required)]
    disk: u64,
    /// Block IO weight, 10 to 1000.
    #[validate(required, min_value(10), max_value(1000))]
    io: i32,
    /// Percent of one thread; 0 is unlimited.
    #[validate(required, min_value(0))]
    cpu: i32,
    /// The CPU threads it may use, like `0-1,3`. Empty for any.
    #[validate(max_length(191), regex(r"\A[0-9,\-]*\z"))]
    threads: Option<String>,
    #[validate(required)]
    oom_disabled: bool,
    #[validate(required, min_value(0))]
    allocation_limit: i32,
    #[validate(required, min_value(0))]
    database_limit: i32,
    #[validate(required, min_value(0))]
    backup_limit: i32,
    /// The primary allocation. It must be the server's, or one being added.
    #[validate(required)]
    allocation_id: u64,
    /// Free allocations on the server's node to give it.
    #[serde(default)]
    #[validate(max_items(100))]
    add_allocation_ids: Vec<u64>,
    /// The server's allocations to take away. Not the primary one.
    #[serde(default)]
    #[validate(max_items(100))]
    remove_allocation_ids: Vec<u64>,
}

/// Change a server's limits and allocations.
#[utoipa::path(
    put,
    path = "/api/v1/admin/servers/{server}/build", operation_id = "updateServerBuild",
    tag = "admin",
    params(("server" = u64, Path)),
    request_body = UpdateBuild,
    responses((status = 200, body = UpdatedServer), (status = 404), (status = 422))
)]
pub async fn update(mut server: Server, Valid(input): Valid<UpdateBuild>) -> laravel::Result<Json<UpdatedServer>> {
    let added = free_allocations("add_allocation_ids", &input.add_allocation_ids, server.node_id, &[]).await?;
    let owned: Vec<u64> = Allocation::query()
        .filter(Allocation::server_id.eq(server.id))
        .pluck(Allocation::id)
        .await?;

    for (index, id) in input.remove_allocation_ids.iter().enumerate() {
        if !owned.contains(id) {
            invalid!(format!("remove_allocation_ids.{index}") => "This allocation isn't the server's.");
        }
        if *id == input.allocation_id {
            invalid!(format!("remove_allocation_ids.{index}") => "The primary allocation can't be removed.");
        }
    }
    let keeps_primary = owned.contains(&input.allocation_id) || added.iter().any(|a| a.id == input.allocation_id);
    if !keeps_primary || input.remove_allocation_ids.contains(&input.allocation_id) {
        invalid!(allocation_id => "The primary allocation must be one of the server's allocations.");
    }

    db::transaction(async |_| {
        if !input.remove_allocation_ids.is_empty() {
            Allocation::query()
                .filter(Allocation::server_id.eq(server.id) & Allocation::id.is_in(input.remove_allocation_ids.clone()))
                .update()
                .server_id(None::<u64>)
                .await?;
        }
        if !added.is_empty() {
            let ids: Vec<u64> = added.iter().map(|a| a.id).collect();
            let claimed = Allocation::query()
                .filter(Allocation::id.is_in(ids.clone()) & Allocation::server_id.is_null())
                .update()
                .server_id(Some(server.id))
                .await?;
            if claimed != ids.len() as u64 {
                invalid!(add_allocation_ids => "Another server just took one of these allocations. Pick again.");
            }
        }

        update!(server {
            memory: input.memory,
            swap: input.swap,
            disk: input.disk,
            io: input.io,
            cpu: input.cpu,
            threads: input.threads.clone().filter(|threads| !threads.is_empty()),
            oom_disabled: input.oom_disabled,
            allocation_limit: input.allocation_limit,
            database_limit: input.database_limit,
            backup_limit: input.backup_limit,
            allocation_id: input.allocation_id,
        })
        .await?;

        Ok(())
    })
    .await?;

    Ok(Json(synced(server.id).await?))
}
