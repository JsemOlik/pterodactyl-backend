use laravel::prelude::*;

use super::{ScheduleParams, find};
use crate::http::server_access::ClientServer;
use crate::permissions::Permission;
use crate::schedules;

/// Run a schedule now, even if it's switched off. Its first task starts straight away; the rest keep their
/// offsets.
#[utoipa::path(
    post,
    path = "/api/v1/servers/{server}/schedules/{schedule}/run", operation_id = "runMyServerSchedule",
    tag = "schedules",
    params(
        ("server" = String, Path, description = "The server's UUID or short id"),
        ("schedule" = u64, Path, description = "The schedule's id"),
    ),
    responses(
        (status = 202),
        (status = 403),
        (status = 404),
        (status = 409, description = "It's already running, or has no tasks")
    )
)]
pub async fn store(
    access: ClientServer,
    Params(params): Params<ScheduleParams>,
    request: Request,
) -> laravel::Result<StatusCode> {
    access.authorize(Permission::ScheduleUpdate)?;
    let schedule = find(&access, &params).await?;

    schedules::run(schedule.id, true).await?;
    access
        .activity("server:schedule.execute", &request)
        .subject(&schedule)
        .property("name", &schedule.name)
        .log()
        .await?;

    Ok(StatusCode::ACCEPTED)
}
