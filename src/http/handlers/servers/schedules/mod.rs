//! Cron timetables that run a server's tasks: console commands, power actions and backups.

pub mod run;
pub mod tasks;

use laravel::http::NoContent;
use laravel::model::{create, update};
use laravel::prelude::*;
use laravel::time::Timestamp;
use laravel::validation::{ValidRequest, invalid};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::http::server_access::{ClientServer, ServerAccess};
use crate::models::{Cron, Schedule, Task, TaskAction};
use crate::permissions::Permission;

#[derive(Serialize, ToSchema)]
#[schema(as = Schedule)]
pub struct ScheduleResource {
    pub id: u64,
    pub name: String,
    /// When it runs, in UTC.
    pub cron: Cron,
    pub is_active: bool,
    /// A run is under way.
    pub is_processing: bool,
    /// Runs are skipped while the server is off.
    pub only_when_online: bool,
    #[schema(value_type = Option<String>, format = DateTime)]
    pub last_run_at: Option<Timestamp>,
    /// Set while it's active.
    #[schema(value_type = Option<String>, format = DateTime)]
    pub next_run_at: Option<Timestamp>,
    /// In the order they run.
    pub tasks: Vec<TaskResource>,
    #[schema(value_type = String, format = DateTime)]
    pub created_at: Timestamp,
    #[schema(value_type = String, format = DateTime)]
    pub updated_at: Timestamp,
}

#[derive(Serialize, ToSchema)]
#[schema(as = ScheduleTask)]
pub struct TaskResource {
    pub id: u64,
    /// Its place in the run, from 1.
    pub sequence_id: i32,
    pub action: TaskAction,
    /// The command, the power signal, or the patterns a backup leaves out (one per line).
    pub payload: String,
    /// Seconds to wait after the previous task.
    pub time_offset: i32,
    /// Waiting for its turn in the current run.
    pub is_queued: bool,
    /// Go on with the next task if this one fails.
    pub continue_on_failure: bool,
    /// For a backup, how many of the backups this task made are kept.
    pub keep: Option<i32>,
    #[schema(value_type = String, format = DateTime)]
    pub created_at: Timestamp,
    #[schema(value_type = String, format = DateTime)]
    pub updated_at: Timestamp,
}

impl From<&Task> for TaskResource {
    fn from(task: &Task) -> Self {
        Self {
            id: task.id,
            sequence_id: task.sequence_id,
            action: task.action,
            payload: task.payload.clone(),
            time_offset: task.time_offset,
            is_queued: task.is_queued,
            continue_on_failure: task.continue_on_failure,
            keep: task.keep,
            created_at: task.created_at,
            updated_at: task.updated_at,
        }
    }
}

impl ScheduleResource {
    pub fn new(schedule: &Schedule, tasks: &[Task]) -> Self {
        Self {
            id: schedule.id,
            name: schedule.name.clone(),
            cron: schedule.cron(),
            is_active: schedule.is_active,
            is_processing: schedule.is_processing,
            only_when_online: schedule.only_when_online,
            last_run_at: schedule.last_run_at,
            next_run_at: schedule.next_run_at.filter(|_| schedule.is_active),
            tasks: tasks.iter().map(TaskResource::from).collect(),
            created_at: schedule.created_at,
            updated_at: schedule.updated_at,
        }
    }

    /// The schedule with its tasks, read fresh.
    pub async fn load(schedule: &Schedule) -> laravel::Result<Self> {
        let tasks = Task::query()
            .filter(Task::schedule_id.eq(schedule.id))
            .order_by(Task::sequence_id)
            .get()
            .await?;

        Ok(Self::new(schedule, &tasks))
    }
}

/// The server's schedules, with their tasks.
#[utoipa::path(
    get,
    path = "/api/v1/servers/{server}/schedules", operation_id = "listMyServerSchedules",
    tag = "schedules",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    responses((status = 200, body = Vec<ScheduleResource>), (status = 403), (status = 404), (status = 409))
)]
pub async fn index(access: ClientServer) -> laravel::Result<Json<Vec<ScheduleResource>>> {
    access.authorize(Permission::ScheduleRead)?;

    let schedules = Schedule::query()
        .filter(Schedule::server_id.eq(access.server.id))
        .order_by(Schedule::id)
        .get()
        .await?;
    let ids: Vec<u64> = schedules.iter().map(|schedule| schedule.id).collect();
    let tasks = Task::query()
        .filter(Task::schedule_id.is_in(ids))
        .order_by(Task::sequence_id)
        .get()
        .await?;

    Ok(Json(
        schedules
            .iter()
            .map(|schedule| {
                let own: Vec<Task> = tasks
                    .iter()
                    .filter(|task| task.schedule_id == schedule.id)
                    .cloned()
                    .collect();
                ScheduleResource::new(schedule, &own)
            })
            .collect(),
    ))
}

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct ScheduleInput {
    #[validate(required, max_length(191))]
    name: String,
    /// When it runs, in UTC.
    cron: CronInput,
    /// Defaults to on.
    #[serde(default = "on")]
    is_active: bool,
    #[serde(default)]
    only_when_online: bool,
}

fn on() -> bool {
    true
}

#[laravel::input]
#[derive(ToSchema)]
pub struct CronInput {
    #[validate(required, max_length(191))]
    minute: String,
    #[validate(required, max_length(191))]
    hour: String,
    #[validate(required, max_length(191))]
    day_of_month: String,
    #[validate(required, max_length(191))]
    month: String,
    #[validate(required, max_length(191))]
    day_of_week: String,
}

impl ScheduleInput {
    /// The cron fields, trimmed, and the first time they fire; a validation error if they never do.
    fn timetable(&self) -> laravel::Result<(Cron, Timestamp)> {
        let cron = Cron {
            minute: self.cron.minute.trim().to_owned(),
            hour: self.cron.hour.trim().to_owned(),
            day_of_month: self.cron.day_of_month.trim().to_owned(),
            month: self.cron.month.trim().to_owned(),
            day_of_week: self.cron.day_of_week.trim().to_owned(),
        };
        match cron.next_after(Timestamp::now()) {
            Some(next) => Ok((cron, next)),
            None => invalid!(cron => "That isn't a valid cron expression, or it never runs."),
        }
    }
}

/// Add a schedule. It has no tasks yet.
#[utoipa::path(
    post,
    path = "/api/v1/servers/{server}/schedules", operation_id = "createMyServerSchedule",
    tag = "schedules",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    request_body = ScheduleInput,
    responses((status = 201, body = ScheduleResource), (status = 403), (status = 404), (status = 409), (status = 422), (status = 429))
)]
pub async fn store(
    access: ClientServer,
    input: ValidRequest<ScheduleInput>,
) -> laravel::Result<(StatusCode, Json<ScheduleResource>)> {
    access.authorize(Permission::ScheduleCreate)?;
    let (cron, next) = input.timetable()?;

    let schedule = create!(Schedule {
        server_id: access.server.id,
        name: input.name.trim(),
        cron_minute: cron.minute,
        cron_hour: cron.hour,
        cron_day_of_month: cron.day_of_month,
        cron_month: cron.month,
        cron_day_of_week: cron.day_of_week,
        is_active: input.is_active,
        only_when_online: input.only_when_online,
        next_run_at: Some(next),
    })
    .await?;

    access
        .activity("server:schedule.create", input.request())
        .subject(&schedule)
        .property("name", &schedule.name)
        .log()
        .await?;

    Ok((StatusCode::CREATED, Json(ScheduleResource::new(&schedule, &[]))))
}

/// One schedule, with its tasks.
#[utoipa::path(
    get,
    path = "/api/v1/servers/{server}/schedules/{schedule}", operation_id = "getMyServerSchedule",
    tag = "schedules",
    params(
        ("server" = String, Path, description = "The server's UUID or short id"),
        ("schedule" = u64, Path, description = "The schedule's id"),
    ),
    responses((status = 200, body = ScheduleResource), (status = 403), (status = 404), (status = 409))
)]
pub async fn show(
    access: ClientServer,
    Params(params): Params<ScheduleParams>,
) -> laravel::Result<Json<ScheduleResource>> {
    access.authorize(Permission::ScheduleRead)?;
    let schedule = find(&access, &params).await?;

    Ok(Json(ScheduleResource::load(&schedule).await?))
}

/// Change a schedule's name, timetable or switches. Its tasks are changed on their own.
#[utoipa::path(
    patch,
    path = "/api/v1/servers/{server}/schedules/{schedule}", operation_id = "updateMyServerSchedule",
    tag = "schedules",
    params(
        ("server" = String, Path, description = "The server's UUID or short id"),
        ("schedule" = u64, Path, description = "The schedule's id"),
    ),
    request_body = ScheduleInput,
    responses((status = 200, body = ScheduleResource), (status = 403), (status = 404), (status = 409), (status = 422))
)]
pub async fn update(
    access: ClientServer,
    Params(params): Params<ScheduleParams>,
    input: ValidRequest<ScheduleInput>,
) -> laravel::Result<Json<ScheduleResource>> {
    access.authorize(Permission::ScheduleUpdate)?;
    let mut schedule = find(&access, &params).await?;
    let (cron, next) = input.timetable()?;
    // Switching it on or off ends a run that got stuck.
    let is_processing = schedule.is_processing && schedule.is_active == input.is_active;

    update!(schedule {
        name: input.name.trim(),
        cron_minute: cron.minute,
        cron_hour: cron.hour,
        cron_day_of_month: cron.day_of_month,
        cron_month: cron.month,
        cron_day_of_week: cron.day_of_week,
        is_active: input.is_active,
        only_when_online: input.only_when_online,
        is_processing,
        next_run_at: Some(next),
    })
    .await?;

    access
        .activity("server:schedule.update", input.request())
        .subject(&schedule)
        .property("name", &schedule.name)
        .property("active", schedule.is_active)
        .log()
        .await?;

    Ok(Json(ScheduleResource::load(&schedule).await?))
}

/// Delete a schedule and its tasks.
#[utoipa::path(
    delete,
    path = "/api/v1/servers/{server}/schedules/{schedule}", operation_id = "deleteMyServerSchedule",
    tag = "schedules",
    params(
        ("server" = String, Path, description = "The server's UUID or short id"),
        ("schedule" = u64, Path, description = "The schedule's id"),
    ),
    responses((status = 204), (status = 403), (status = 404), (status = 409))
)]
pub async fn destroy(
    access: ClientServer,
    Params(params): Params<ScheduleParams>,
    request: Request,
) -> laravel::Result<NoContent> {
    access.authorize(Permission::ScheduleDelete)?;
    let schedule = find(&access, &params).await?;
    let name = schedule.name.clone();
    schedule.delete().await?;

    access
        .activity("server:schedule.delete", &request)
        .property("name", name)
        .log()
        .await?;

    Ok(NoContent)
}

#[derive(Deserialize)]
pub struct ScheduleParams {
    schedule: String,
}

/// The server's schedule the route names.
async fn find(access: &ServerAccess, params: &ScheduleParams) -> laravel::Result<Schedule> {
    let id = params.schedule.parse::<u64>().map_err(|_| laravel::abort(404))?;

    Schedule::first_where(Schedule::server_id.eq(access.server.id) & Schedule::id.eq(id))
        .await?
        .ok_or_else(|| laravel::abort(404))
}
