//! The steps of a schedule's run. Each has a place (`sequence_id`, from 1) that the others shift around.

use laravel::config::Section;
use laravel::db;
use laravel::http::NoContent;
use laravel::model::{create, update};
use laravel::prelude::*;
use laravel::validation::{ValidRequest, invalid};
use serde::Deserialize;
use utoipa::ToSchema;

use super::{ScheduleResource, find};
use crate::config::schedules::Schedules;
use crate::http::server_access::{ClientServer, ServerAccess};
use crate::models::{POWER_SIGNALS, Schedule, Task, TaskAction};
use crate::permissions::Permission;

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct TaskInput {
    #[validate(required)]
    action: TaskAction,
    /// The command to type, the power signal (`start`, `stop`, `restart` or `kill`), or for a backup the patterns
    /// to leave out, one per line.
    #[validate(max_length(10_000))]
    payload: Option<String>,
    /// For a backup, how many of the backups this task made to keep. Older ones are deleted once a new one is
    /// finished; locked ones and ones made another way stay. Without it, only the server's backup limit counts.
    #[validate(min_value(1))]
    keep: Option<i32>,
    /// Seconds to wait after the previous task, up to 15 minutes.
    #[validate(required, min_value(0), max_value(900))]
    time_offset: i32,
    /// Where it goes in the run. Defaults to the end for a new task, and to where it is for an existing one.
    #[validate(min_value(1))]
    sequence_id: Option<i32>,
    /// Go on with the next task if this one fails.
    #[serde(default)]
    continue_on_failure: bool,
}

impl TaskInput {
    /// Checks the payload fits the action, and that the user may do what the task would do.
    fn check(&self, access: &ServerAccess) -> laravel::Result<String> {
        access.authorize(Permission::ScheduleUpdate)?;
        let given = self.payload.as_deref().unwrap_or_default();
        let payload = match self.action {
            TaskAction::Command if given.trim().is_empty() => {
                invalid!(payload => "Enter the command to run.")
            }
            TaskAction::Power if !POWER_SIGNALS.contains(&given.trim()) => {
                invalid!(payload => "Choose start, stop, restart or kill.")
            }
            TaskAction::Backup if access.server.backup_limit <= 0 => {
                invalid!(action => "This server can't have backups.")
            }
            TaskAction::Command | TaskAction::Power => given.trim().to_owned(),
            TaskAction::Backup => given.trim_end().to_owned(),
        };
        if let Some(permission) = self.action.permission(&payload) {
            access.authorize(permission)?;
        }
        if self.keep().is_some_and(|keep| keep > access.server.backup_limit) {
            invalid!(keep => format!("This server can have {} backups at most.", access.server.backup_limit));
        }

        Ok(payload)
    }

    fn keep(&self) -> Option<i32> {
        self.keep.filter(|_| self.action == TaskAction::Backup)
    }
}

/// Add a task to a schedule.
#[utoipa::path(
    post,
    path = "/api/v1/servers/{server}/schedules/{schedule}/tasks", operation_id = "createMyServerScheduleTask",
    tag = "schedules",
    params(
        ("server" = String, Path, description = "The server's UUID or short id"),
        ("schedule" = u64, Path, description = "The schedule's id"),
    ),
    request_body = TaskInput,
    responses(
        (status = 201, body = ScheduleResource),
        (status = 403),
        (status = 404),
        (status = 409, description = "The schedule has as many tasks as it can"),
        (status = 422)
    )
)]
pub async fn store(
    access: ClientServer,
    limits: Section<Schedules>,
    Params(params): Params<super::ScheduleParams>,
    input: ValidRequest<TaskInput>,
) -> laravel::Result<(StatusCode, Json<ScheduleResource>)> {
    let payload = input.check(&access)?;
    let schedule = find(&access, &params).await?;

    let task = db::transaction(async |_| {
        lock(&schedule).await?;
        let count = Task::query().filter(Task::schedule_id.eq(schedule.id)).count().await?;
        if count >= limits.task_limit {
            return Err(laravel::abort_with(
                409,
                format!("A schedule can have {} tasks at most.", limits.task_limit),
            ));
        }
        let next = i32::try_from(count).unwrap_or(i32::MAX) + 1;
        let sequence_id = input.sequence_id.map_or(next, |requested| requested.min(next));
        if sequence_id < next {
            Task::query()
                .filter(Task::schedule_id.eq(schedule.id) & Task::sequence_id.ge(sequence_id))
                .increment(Task::sequence_id, 1)
                .await?;
        }

        create!(Task {
            schedule_id: schedule.id,
            sequence_id,
            action: input.action,
            payload: &payload,
            time_offset: input.time_offset,
            continue_on_failure: input.continue_on_failure,
            keep: input.keep(),
        })
        .await
    })
    .await?;

    access
        .activity("server:task.create", input.request())
        .subject(&schedule)
        .subject(&task)
        .property("name", &schedule.name)
        .property("action", task.action)
        .property("payload", &task.payload)
        .log()
        .await?;

    Ok((StatusCode::CREATED, Json(ScheduleResource::load(&schedule).await?)))
}

/// Change a task, or move it within the run.
#[utoipa::path(
    patch,
    path = "/api/v1/servers/{server}/schedules/{schedule}/tasks/{task}", operation_id = "updateMyServerScheduleTask",
    tag = "schedules",
    params(
        ("server" = String, Path, description = "The server's UUID or short id"),
        ("schedule" = u64, Path, description = "The schedule's id"),
        ("task" = u64, Path, description = "The task's id"),
    ),
    request_body = TaskInput,
    responses((status = 200, body = ScheduleResource), (status = 403), (status = 404), (status = 422))
)]
pub async fn update(
    access: ClientServer,
    Params(params): Params<TaskParams>,
    input: ValidRequest<TaskInput>,
) -> laravel::Result<Json<ScheduleResource>> {
    let payload = input.check(&access)?;
    let schedule = find(&access, &params.schedule()).await?;
    // Changing a task needs the permission for what it does now, as well as for what it'll do.
    let current = find_task(&schedule, &params).await?;
    if let Some(permission) = current.action.permission(&current.payload) {
        access.authorize(permission)?;
    }

    let task = db::transaction(async |_| {
        lock(&schedule).await?;
        let mut task = find_task(&schedule, &params).await?;
        let count = Task::query().filter(Task::schedule_id.eq(schedule.id)).count().await?;
        let last = i32::try_from(count).unwrap_or(i32::MAX);
        let sequence_id = input
            .sequence_id
            .map_or(task.sequence_id, |requested| requested.min(last));
        let others = Task::query().filter(Task::schedule_id.eq(schedule.id) & Task::id.ne(task.id));
        if sequence_id < task.sequence_id {
            others
                .filter(Task::sequence_id.ge(sequence_id) & Task::sequence_id.lt(task.sequence_id))
                .increment(Task::sequence_id, 1)
                .await?;
        } else if sequence_id > task.sequence_id {
            others
                .filter(Task::sequence_id.gt(task.sequence_id) & Task::sequence_id.le(sequence_id))
                .decrement(Task::sequence_id, 1)
                .await?;
        }

        update!(task {
            sequence_id,
            action: input.action,
            payload: &payload,
            time_offset: input.time_offset,
            continue_on_failure: input.continue_on_failure,
            keep: input.keep(),
        })
        .await?;

        Ok(task)
    })
    .await?;

    access
        .activity("server:task.update", input.request())
        .subject(&schedule)
        .subject(&task)
        .property("name", &schedule.name)
        .property("action", task.action)
        .property("payload", &task.payload)
        .log()
        .await?;

    Ok(Json(ScheduleResource::load(&schedule).await?))
}

/// Remove a task. The ones after it move up.
#[utoipa::path(
    delete,
    path = "/api/v1/servers/{server}/schedules/{schedule}/tasks/{task}", operation_id = "deleteMyServerScheduleTask",
    tag = "schedules",
    params(
        ("server" = String, Path, description = "The server's UUID or short id"),
        ("schedule" = u64, Path, description = "The schedule's id"),
        ("task" = u64, Path, description = "The task's id"),
    ),
    responses((status = 204), (status = 403), (status = 404))
)]
pub async fn destroy(
    access: ClientServer,
    Params(params): Params<TaskParams>,
    request: Request,
) -> laravel::Result<NoContent> {
    access.authorize(Permission::ScheduleUpdate)?;
    let schedule = find(&access, &params.schedule()).await?;

    let task = db::transaction(async |_| {
        lock(&schedule).await?;
        let task = find_task(&schedule, &params).await?;
        Task::query()
            .filter(Task::schedule_id.eq(schedule.id) & Task::sequence_id.gt(task.sequence_id))
            .decrement(Task::sequence_id, 1)
            .await?;
        let deleted = task.clone();
        task.delete().await?;

        Ok(deleted)
    })
    .await?;

    access
        .activity("server:task.delete", &request)
        .subject(&schedule)
        .property("name", &schedule.name)
        .property("action", task.action)
        .property("payload", &task.payload)
        .log()
        .await?;

    Ok(NoContent)
}

#[derive(Deserialize)]
pub struct TaskParams {
    schedule: String,
    task: String,
}

impl TaskParams {
    fn schedule(&self) -> super::ScheduleParams {
        super::ScheduleParams {
            schedule: self.schedule.clone(),
        }
    }
}

/// Holds the schedule's row, so tasks are numbered by one request at a time.
async fn lock(schedule: &Schedule) -> laravel::Result<()> {
    Schedule::query()
        .filter(Schedule::id.eq(schedule.id))
        .lock_for_update()
        .first()
        .await?;

    Ok(())
}

async fn find_task(schedule: &Schedule, params: &TaskParams) -> laravel::Result<Task> {
    let id = params.task.parse::<u64>().map_err(|_| laravel::abort(404))?;

    Task::first_where(Task::schedule_id.eq(schedule.id) & Task::id.eq(id))
        .await?
        .ok_or_else(|| laravel::abort(404))
}
