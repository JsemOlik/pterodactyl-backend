use std::net::IpAddr;

use laravel::db;
use laravel::http::{NoContent, Request};
use laravel::model::update;
use laravel::prelude::*;
use laravel::validation::{ValidRequest, invalid};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::http::server_access::{ClientServer, ServerAccess};
use crate::models::{Allocation, Server};
use crate::permissions::Permission;

#[derive(Serialize, ToSchema)]
#[schema(as = MyServerAllocation)]
pub struct ServerAllocation {
    pub id: u64,
    #[schema(value_type = String)]
    pub ip: IpAddr,
    pub ip_alias: Option<String>,
    pub port: i32,
    pub notes: Option<String>,
    /// The allocation players connect to.
    pub is_default: bool,
}

impl ServerAllocation {
    fn new(allocation: Allocation, primary: u64) -> Self {
        Self {
            is_default: allocation.id == primary,
            id: allocation.id,
            ip: allocation.ip,
            ip_alias: allocation.ip_alias,
            port: allocation.port,
            notes: allocation.notes,
        }
    }
}

#[derive(Deserialize)]
pub struct AllocationParams {
    allocation: u64,
}

#[utoipa::path(
    get,
    path = "/api/v1/servers/{server}/allocations", operation_id = "listMyServerAllocations",
    tag = "servers",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    responses((status = 200, body = Vec<ServerAllocation>), (status = 403), (status = 404), (status = 409))
)]
pub async fn index(access: ClientServer) -> laravel::Result<Json<Vec<ServerAllocation>>> {
    access.authorize(Permission::AllocationRead)?;

    Ok(Json(list(&access).await?))
}

/// Take a free allocation on the server's node and IP, up to the server's allocation limit.
#[utoipa::path(
    post,
    path = "/api/v1/servers/{server}/allocations", operation_id = "createMyServerAllocation",
    tag = "servers",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    responses(
        (status = 201, body = ServerAllocation),
        (status = 403),
        (status = 404),
        (status = 409, description = "The limit is reached, or the node has no free allocations")
    )
)]
pub async fn store(access: ClientServer, request: Request) -> laravel::Result<(StatusCode, Json<ServerAllocation>)> {
    access.authorize(Permission::AllocationCreate)?;
    let server = &access.server;

    let used = Allocation::query()
        .filter(Allocation::server_id.eq(server.id))
        .count()
        .await?;
    if used >= u64::try_from(server.allocation_limit).unwrap_or(0) {
        return Err(laravel::abort_with(409, "This server can't have more allocations."));
    }
    let primary = Allocation::find_or_fail(server.allocation_id).await?;

    let claimed = db::transaction(async |_| {
        let free = Allocation::query()
            .filter(
                Allocation::node_id.eq(server.node_id)
                    & Allocation::ip.eq(primary.ip)
                    & Allocation::server_id.is_null(),
            )
            .order_by(db::random())
            .lock_for_update()
            .first()
            .await?;
        let Some(mut allocation) = free else {
            return Err(laravel::abort_with(
                409,
                "There are no free allocations left on this server's IP.",
            ));
        };
        update!(allocation {
            server_id: Some(server.id)
        })
        .await?;
        Ok(allocation)
    })
    .await?;

    access
        .activity("server:allocation.create", &request)
        .property("allocation", format!("{}:{}", claimed.ip, claimed.port))
        .log()
        .await?;

    Ok((
        StatusCode::CREATED,
        Json(ServerAllocation::new(claimed, server.allocation_id)),
    ))
}

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
#[schema(as = UpdateMyServerAllocation)]
pub struct UpdateAllocation {
    /// Left as they are when not sent; empty clears them.
    #[validate(max_length(255))]
    notes: Option<String>,
    /// Make this the allocation players connect to. It applies the next time the server starts.
    #[serde(default)]
    primary: bool,
}

/// Change an allocation's notes, or make it the primary one.
#[utoipa::path(
    patch,
    path = "/api/v1/servers/{server}/allocations/{allocation}", operation_id = "updateMyServerAllocation",
    tag = "servers",
    params(
        ("server" = String, Path, description = "The server's UUID or short id"),
        ("allocation" = u64, Path),
    ),
    request_body = UpdateAllocation,
    responses((status = 200, body = Vec<ServerAllocation>), (status = 403), (status = 404), (status = 409), (status = 422))
)]
pub async fn update(
    mut access: ClientServer,
    Params(params): Params<AllocationParams>,
    input: ValidRequest<UpdateAllocation>,
) -> laravel::Result<Json<Vec<ServerAllocation>>> {
    access.authorize(Permission::AllocationUpdate)?;
    let mut allocation = owned(&access, params.allocation).await?;

    if let Some(notes) = &input.notes {
        let notes = Some(notes.trim().to_owned()).filter(|notes| !notes.is_empty());
        if notes != allocation.notes {
            update!(allocation { notes: notes.clone() }).await?;
            access
                .activity("server:allocation.notes", input.request())
                .property("allocation", format!("{}:{}", allocation.ip, allocation.port))
                .property("new", notes)
                .log()
                .await?;
        }
    }
    if input.primary && access.server.allocation_id != allocation.id {
        let server: &mut Server = &mut access.0.server;
        update!(server {
            allocation_id: allocation.id
        })
        .await?;
        access
            .activity("server:allocation.primary", input.request())
            .property("allocation", format!("{}:{}", allocation.ip, allocation.port))
            .log()
            .await?;
    }

    Ok(Json(list(&access).await?))
}

/// Give an allocation back. The primary one can't be.
#[utoipa::path(
    delete,
    path = "/api/v1/servers/{server}/allocations/{allocation}", operation_id = "deleteMyServerAllocation",
    tag = "servers",
    params(
        ("server" = String, Path, description = "The server's UUID or short id"),
        ("allocation" = u64, Path),
    ),
    responses((status = 204), (status = 403), (status = 404), (status = 409))
)]
pub async fn destroy(
    access: ClientServer,
    Params(params): Params<AllocationParams>,
    request: Request,
) -> laravel::Result<NoContent> {
    access.authorize(Permission::AllocationDelete)?;
    let mut allocation = owned(&access, params.allocation).await?;
    if allocation.id == access.server.allocation_id {
        return Err(laravel::abort_with(409, "The primary allocation can't be removed."));
    }

    update!(allocation {
        server_id: None::<u64>,
        notes: None::<String>
    })
    .await?;
    access
        .activity("server:allocation.delete", &request)
        .property("allocation", format!("{}:{}", allocation.ip, allocation.port))
        .log()
        .await?;

    Ok(NoContent)
}

async fn owned(access: &ServerAccess, id: u64) -> laravel::Result<Allocation> {
    match Allocation::query()
        .filter(Allocation::id.eq(id) & Allocation::server_id.eq(access.server.id))
        .first()
        .await?
    {
        Some(allocation) => Ok(allocation),
        None => invalid!(allocation => "This allocation isn't the server's."),
    }
}

async fn list(access: &ServerAccess) -> laravel::Result<Vec<ServerAllocation>> {
    let mut allocations: Vec<ServerAllocation> = Allocation::query()
        .filter(Allocation::server_id.eq(access.server.id))
        .get()
        .await?
        .into_iter()
        .map(|allocation| ServerAllocation::new(allocation, access.server.allocation_id))
        .collect();
    allocations.sort_by_key(|allocation| (!allocation.is_default, allocation.ip, allocation.port));

    Ok(allocations)
}
