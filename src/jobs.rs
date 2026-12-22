//! Work that runs on the queue.

use laravel::model::update;
use laravel::prelude::*;
use laravel::queue::{Queueable, job};
use laravel::str::Uuid;

use crate::config::backups::Backups;
use crate::models::{Node, Schedule, Server, Task, TaskAction};
use crate::{alerts, backups, schedules, wings};

/// Has Wings drop a user's open websockets and SFTP sessions on a server, after their access to it changed.
/// Retries for a while in case the node is briefly unreachable.
#[derive(Queueable)]
pub struct RevokeServerAccess {
    pub user: Uuid,
    pub server_id: u64,
}

#[job(tries = 3, backoff = [10.seconds(), 30.seconds()])]
impl RevokeServerAccess {
    async fn handle(self) -> laravel::Result<()> {
        // A server deleted in the meantime has nothing left to revoke.
        let Some(server) = Server::find(self.server_id).await? else {
            return Ok(());
        };
        let node = Node::find_or_fail(server.node_id).await?;

        wings::deauthorize_user(&node, self.user, &[server.uuid]).await?;

        Ok(())
    }
}

/// Deletes the backups a scheduled task made beyond the number it keeps.
#[derive(Queueable)]
pub struct PruneBackups {
    pub task_id: u64,
}

#[job(tries = 3, timeout = 120.seconds(), backoff = [60.seconds(), 300.seconds()])]
impl PruneBackups {
    async fn handle(self) -> laravel::Result<()> {
        // Deleted in the meantime, so its backups are nobody's to delete.
        let Some(task) = Task::find(self.task_id).await? else {
            return Ok(());
        };
        let schedule = Schedule::find_or_fail(task.schedule_id).await?;
        let server = Server::find_or_fail(schedule.server_id).await?;
        let node = Node::find_or_fail(server.node_id).await?;

        backups::prune(laravel::config().section::<Backups>(), &node, &server, &task).await
    }
}

/// Runs one task of a schedule's run, then queues the next one after its offset, or ends the run.
#[derive(Queueable)]
pub struct RunScheduleTask {
    pub task_id: u64,
    /// Started by hand, so it runs even if the schedule is switched off.
    pub manual: bool,
}

// Not retried: running a command or a power action twice is worse than stopping.
#[job(timeout = 60.seconds())]
impl RunScheduleTask {
    async fn handle(self) -> laravel::Result<()> {
        // Deleted while it waited.
        let Some(mut task) = Task::find(self.task_id).await? else {
            return Ok(());
        };
        let Some(schedule) = Schedule::find(task.schedule_id).await? else {
            return Ok(());
        };
        let server = Server::find_or_fail(schedule.server_id).await?;
        // Switched off since it was queued, or the server was suspended, reinstalled or is restoring meanwhile.
        if (!schedule.is_active && !self.manual) || server.status.is_some() {
            return schedules::finish(schedule.id).await;
        }
        let node = Node::find_or_fail(server.node_id).await?;

        let performed = schedules::perform(&task, &server, &node, &laravel::config()).await;
        if performed.is_err()
            && task.action == TaskAction::Backup
            && let Err(error) = alerts::backup_failed(&server, None).await
        {
            tracing::warn!(task = task.id, ?error, "couldn't email about a failed backup");
        }
        if let Err(error) = performed
            && !task.continue_on_failure
        {
            tracing::warn!(
                schedule = schedule.id,
                task = task.id,
                ?error,
                "a scheduled task failed; ending the run"
            );
            return schedules::finish(schedule.id).await;
        }
        update!(task { is_queued: false }).await?;

        let next = Task::query()
            .filter(Task::schedule_id.eq(schedule.id) & Task::sequence_id.gt(task.sequence_id))
            .order_by(Task::sequence_id)
            .first()
            .await?;
        let Some(mut next) = next else {
            return schedules::finish(schedule.id).await;
        };
        update!(next { is_queued: true }).await?;
        let dispatched = RunScheduleTask {
            task_id: next.id,
            manual: self.manual,
        }
        .dispatch()
        .delay(i64::from(next.time_offset.max(0)).seconds())
        .await;
        if let Err(error) = dispatched {
            schedules::finish(schedule.id).await?;
            return Err(error);
        }

        Ok(())
    }
}
