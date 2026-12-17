use laravel::auth::Authenticated;
use laravel::db;
use laravel::model::update;
use laravel::prelude::*;
use laravel::validation::{InvalidInput, Sometimes, ValidatesRequest};
use serde_json::Value;

use super::servers::{FeatureLimits, render};
use super::users::ShowQuery;
use crate::http::fractal::{may_write, write_include};
use crate::http::guards::ApplicationCaller;
use crate::models::{Allocation, Resource, Server};
use crate::servers;

#[laravel::input]
pub struct BuildLimits {
    memory: Option<u64>,
    #[validate(min_value(-1))]
    swap: Option<i64>,
    #[validate(min_value(10), max_value(1000))]
    io: Option<i32>,
    #[validate(min_value(0))]
    cpu: Option<i32>,
    #[validate(max_length(191), regex(r"\A[0-9,\-]+\z"))]
    threads: Sometimes<Option<String>>,
    disk: Option<u64>,
}

/// A server's limits and allocations. The limits may come under `limits` or, as the old panel also took them, at
/// the top level.
#[laravel::input]
pub struct UpdateBuild {
    allocation: Option<u64>,
    oom_disabled: Option<bool>,
    limits: Option<BuildLimits>,
    memory: Option<u64>,
    #[validate(min_value(-1))]
    swap: Option<i64>,
    #[validate(min_value(10), max_value(1000))]
    io: Option<i32>,
    #[validate(min_value(0))]
    cpu: Option<i32>,
    #[validate(max_length(191), regex(r"\A[0-9,\-]+\z"))]
    threads: Sometimes<Option<String>>,
    disk: Option<u64>,
    #[serde(default)]
    #[validate(max_items(100))]
    add_allocations: Vec<u64>,
    #[serde(default)]
    #[validate(max_items(100))]
    remove_allocations: Vec<u64>,
    #[validate(required)]
    feature_limits: FeatureLimits,
    include: Option<String>,
}

impl ValidatesRequest for UpdateBuild {
    async fn authorize(request: &Request) -> laravel::Result<bool> {
        may_write(request, Resource::Servers).await
    }
}

impl UpdateBuild {
    /// A limit from `limits`, or from the top level when there's no `limits`.
    fn limit<T: Copy>(
        &self,
        name: &str,
        nested: impl Fn(&BuildLimits) -> Option<T>,
        top: Option<T>,
        invalid: &mut InvalidInput,
    ) -> Option<T> {
        let (value, field) = match &self.limits {
            Some(limits) => (nested(limits), format!("limits.{name}")),
            None => (top, name.to_owned()),
        };
        if value.is_none() {
            invalid.add(field.as_str(), format!("The {field} field is required."));
        }
        value
    }

    fn threads(&self) -> Option<Option<String>> {
        match &self.limits {
            Some(limits) => limits.threads.present().cloned(),
            None => self.threads.present().cloned(),
        }
    }
}

/// Change a server's limits and allocations, then have Wings pick them up.
pub async fn update(
    Authenticated(caller): Authenticated<ApplicationCaller>,
    mut server: Server,
    Query(query): Query<ShowQuery>,
    Valid(input): Valid<UpdateBuild>,
) -> laravel::Result<Json<Value>> {
    let mut invalid = InvalidInput::new();
    let memory = input.limit("memory", |limits| limits.memory, input.memory, &mut invalid);
    let swap = input.limit("swap", |limits| limits.swap, input.swap, &mut invalid);
    let io = input.limit("io", |limits| limits.io, input.io, &mut invalid);
    let cpu = input.limit("cpu", |limits| limits.cpu, input.cpu, &mut invalid);
    let disk = input.limit("disk", |limits| limits.disk, input.disk, &mut invalid);
    if let Some(id) = input.allocation {
        match Allocation::find(id).await? {
            None => {
                invalid.add("allocation", "The selected allocation is invalid.");
            }
            Some(_) => {
                let taken = Server::query()
                    .filter(Server::allocation_id.eq(id) & Server::id.ne(server.id))
                    .exists()
                    .await?;
                if taken {
                    invalid.add("allocation", "The allocation has already been taken.");
                }
            }
        }
    }
    if !invalid.is_empty() {
        return Err(invalid.into());
    }

    let primary = db::transaction(async |_| {
        let mut primary = input.allocation.unwrap_or(server.allocation_id);
        let mut fallback = None;
        if !input.add_allocations.is_empty() {
            let mut free: Vec<u64> = Allocation::query()
                .filter(
                    Allocation::node_id.eq(server.node_id)
                        & Allocation::id.is_in(input.add_allocations.clone())
                        & Allocation::server_id.is_null(),
                )
                .lock_for_update()
                .pluck(Allocation::id)
                .await?;
            free.sort_unstable();
            fallback = free.first().copied();
            Allocation::query()
                .filter(Allocation::id.is_in(free))
                .update()
                .server_id(Some(server.id))
                .notes(None::<String>)
                .await?;
        }
        if !input.remove_allocations.is_empty() {
            if input.remove_allocations.contains(&primary) {
                primary = fallback.ok_or_else(|| {
                    laravel::abort_with(
                        400,
                        "You are attempting to delete the default allocation for this server but there is no fallback allocation to use.",
                    )
                })?;
            }
            let removed: Vec<u64> = input
                .remove_allocations
                .iter()
                .copied()
                .filter(|id| !input.add_allocations.contains(id))
                .collect();
            Allocation::query()
                .filter(
                    Allocation::node_id.eq(server.node_id)
                        & Allocation::server_id.eq(server.id)
                        & Allocation::id.is_in(removed),
                )
                .update()
                .server_id(None::<u64>)
                .notes(None::<String>)
                .await?;
        }
        if primary != server.allocation_id {
            let owned = Allocation::query()
                .filter(Allocation::id.eq(primary) & Allocation::server_id.eq(server.id))
                .exists()
                .await?;
            if !owned {
                return Err(laravel::abort_with(
                    400,
                    "The requested default allocation is not currently assigned to this server.",
                ));
            }
        }

        Ok(primary)
    })
    .await?;

    let threads = input.threads().map_or_else(
        || server.threads.clone(),
        |threads| threads.filter(|threads| !threads.is_empty()),
    );
    let limits = &input.feature_limits;
    update!(server {
        memory: memory.unwrap_or_default(),
        swap: swap.unwrap_or_default(),
        io: io.unwrap_or_default(),
        cpu: cpu.unwrap_or_default(),
        disk: disk.unwrap_or_default(),
        threads,
        oom_disabled: input.oom_disabled.unwrap_or(server.oom_disabled),
        allocation_id: primary,
        database_limit: limits.databases.unwrap_or(0),
        allocation_limit: limits.allocations.unwrap_or(0),
        backup_limit: limits.backups.unwrap_or(0),
    })
    .await?;
    servers::sync(&server).await?;

    render(
        caller,
        server,
        write_include(query.include.as_deref(), input.include.as_deref()),
    )
    .await
}
