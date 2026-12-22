//! Running schedules: a run claims the schedule, then its tasks run one after another on the queue, each after its
//! `time_offset`. Ported from the PHP panel's `ProcessSchedule` and `RunTaskJob`.

use laravel::config::Config;
use laravel::db;
use laravel::model::update;
use laravel::prelude::*;
use laravel::time::Timestamp;

use crate::activity::Activity;
use crate::alerts;
use crate::backups::{self, NewBackup, Started};
use crate::config::backups::Backups;
use crate::jobs::RunScheduleTask;
use crate::models::{Node, Schedule, Server, Task, TaskAction};
use crate::wings;

/// Starts a run: marks the schedule as running, works out its next run, and queues its first task. `manual` runs
/// happen even when the schedule is switched off, and start their first task straight away.
pub async fn run(schedule_id: u64, manual: bool) -> laravel::Result<()> {
    let (schedule, first) = db::transaction(async |_| {
        let schedule = Schedule::query()
            .filter(Schedule::id.eq(schedule_id))
            .lock_for_update()
            .first()
            .await?
            .ok_or_else(|| laravel::abort(404))?;
        if schedule.is_processing {
            return Err(laravel::abort_with(409, "This schedule is already running."));
        }
        let mut first = Task::query()
            .filter(Task::schedule_id.eq(schedule.id))
            .order_by(Task::sequence_id)
            .first()
            .await?
            .ok_or_else(|| laravel::abort_with(409, "This schedule has no tasks to run."))?;

        let mut schedule = schedule;
        let next_run_at = schedule.cron().next_after(Timestamp::now());
        update!(schedule {
            is_processing: true,
            next_run_at,
        })
        .await?;
        update!(first { is_queued: true }).await?;

        Ok((schedule, first))
    })
    .await?;

    if schedule.only_when_online && !is_online(&schedule).await? {
        return finish(schedule.id).await;
    }

    let delay = if manual { 0 } else { first.time_offset.max(0) };
    let job = RunScheduleTask {
        task_id: first.id,
        manual,
    };
    if let Err(error) = job.dispatch().delay(i64::from(delay).seconds()).await {
        finish(schedule.id).await?;
        return Err(error);
    }

    Ok(())
}

/// Ends a run, whether it got through every task or stopped early.
pub async fn finish(schedule_id: u64) -> laravel::Result<()> {
    db::transaction(async |_| {
        let Some(mut schedule) = Schedule::query()
            .filter(Schedule::id.eq(schedule_id))
            .lock_for_update()
            .first()
            .await?
        else {
            return Ok(());
        };
        Task::query()
            .filter(Task::schedule_id.eq(schedule_id) & Task::is_queued.eq(true))
            .update()
            .is_queued(false)
            .await?;
        update!(schedule {
            is_processing: false,
            last_run_at: Some(Timestamp::now()),
        })
        .await?;

        Ok(())
    })
    .await
}

/// Runs schedules that are due, on servers that are usable. Called every minute by the scheduler.
pub async fn run_due() -> laravel::Result<()> {
    let due = Schedule::query()
        .filter(
            Schedule::is_active.eq(true)
                & Schedule::is_processing.eq(false)
                & Schedule::next_run_at.le(Timestamp::now()),
        )
        .get()
        .await?;

    for schedule in due {
        let server = Server::find(schedule.server_id).await?;
        if server.is_none_or(|server| server.status.is_some()) {
            continue;
        }
        let has_tasks = Task::query().filter(Task::schedule_id.eq(schedule.id)).count().await? > 0;
        if !has_tasks {
            continue;
        }
        if let Err(error) = run(schedule.id, false).await {
            tracing::warn!(schedule = schedule.id, ?error, "couldn't run a schedule");
        }
    }

    Ok(())
}

/// Does one task, and reports whether the run should go on.
pub async fn perform(task: &Task, server: &Server, node: &Node, config: &Config) -> laravel::Result<()> {
    // The egg may have changed since this task was scheduled.
    if let Some(cap) = task.action.permission(&task.payload).and_then(|p| p.capability())
        && !crate::models::Egg::find_or_fail(server.egg_id)
            .await?
            .capabilities()
            .contains(&cap)
    {
        return Err(laravel::abort(403));
    }
    match task.action {
        TaskAction::Command => {
            wings::send_command(node, server, &task.payload)
                .await
                .map_err(|error| wings::error(node, server, error))?;
            // The only commands worth a line in the log, so it's clear why the server stopped.
            if alerts::stops(&task.payload) {
                Activity::system("server:console.command")
                    .subject(server)
                    .property("command", task.payload.trim())
                    .log()
                    .await?;
            }
            Ok(())
        }
        TaskAction::Power => {
            let action = task.payload.trim();
            wings::power(node, server, action)
                .await
                .map_err(|error| wings::error(node, server, error))?;
            let event = match action {
                "start" => "server:power.start",
                "stop" => "server:power.stop",
                "restart" => "server:power.restart",
                _ => "server:power.kill",
            };
            Activity::system(event).subject(server).log().await?;
            Ok(())
        }
        TaskAction::Backup => {
            let Started { backup, rotated } = backups::start(
                config.section::<Backups>(),
                node,
                server,
                NewBackup {
                    name: None,
                    is_locked: false,
                    ignored_files: task.payload.lines().map(ToOwned::to_owned).collect(),
                },
                true,
            )
            .await?;
            Activity::system("server:backup.start")
                .subject(server)
                .subject(&backup)
                .property("name", &backup.name)
                .property("locked", false)
                .log()
                .await?;
            for old in rotated {
                Activity::system("server:backup.delete")
                    .subject(server)
                    .property("name", &old.name)
                    .property("failed", false)
                    .property("rotated", true)
                    .log()
                    .await?;
            }
            Ok(())
        }
    }
}

/// Whether Wings says the server is running, for schedules that only run then. An unreachable node counts as off.
async fn is_online(schedule: &Schedule) -> laravel::Result<bool> {
    let server = Server::find_or_fail(schedule.server_id).await?;
    let node = Node::find_or_fail(server.node_id).await?;

    Ok(match wings::server_details(&node, &server).await {
        Ok(details) => !matches!(details.state.as_str(), "offline" | "stopping"),
        Err(_) => false,
    })
}
