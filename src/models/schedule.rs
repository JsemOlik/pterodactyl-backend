use laravel::model::{BelongsTo, Faker, HasMany, IntoCreate, create, factory, model};
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::models::Server;
use crate::permissions::Permission;

/// A cron timetable for a server's tasks, which run one after another each time it fires (in UTC).
#[model]
pub struct Schedule {
    pub id: u64,
    pub server_id: u64,
    pub name: String,
    pub cron_minute: String,
    pub cron_hour: String,
    pub cron_day_of_month: String,
    pub cron_month: String,
    pub cron_day_of_week: String,
    #[default]
    pub is_active: bool,
    #[default]
    pub is_processing: bool,
    #[default]
    pub only_when_online: bool,
    pub last_run_at: Option<Timestamp>,
    pub next_run_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    #[belongs_to]
    pub server: BelongsTo<Server>,
    #[has_many]
    pub tasks: HasMany<Task>,
}

/// The five cron fields, as people write them.
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct Cron {
    pub minute: String,
    pub hour: String,
    pub day_of_month: String,
    pub month: String,
    pub day_of_week: String,
}

impl Cron {
    /// The first time after `after` the timetable fires, or `None` when the fields aren't a valid cron
    /// expression (or never fire, like `0 0 31 2 *`).
    pub fn next_after(&self, after: Timestamp) -> Option<Timestamp> {
        let fields = [
            &self.minute,
            &self.hour,
            &self.day_of_month,
            &self.month,
            &self.day_of_week,
        ];
        // One word per field, so a field can't smuggle in another field or a timezone.
        if fields
            .iter()
            .any(|field| field.is_empty() || field.contains(char::is_whitespace))
        {
            return None;
        }
        let expression = format!(
            "{} {} {} {} {} UTC",
            self.minute, self.hour, self.day_of_month, self.month, self.day_of_week
        );
        let crontab = cronexpr::parse_crontab(&expression).ok()?;
        let next = crontab.find_next(after.to_string().as_str()).ok()?;

        Timestamp::from_second(next.timestamp().as_second()).ok()
    }
}

impl Schedule {
    pub fn cron(&self) -> Cron {
        Cron {
            minute: self.cron_minute.clone(),
            hour: self.cron_hour.clone(),
            day_of_month: self.cron_day_of_month.clone(),
            month: self.cron_month.clone(),
            day_of_week: self.cron_day_of_week.clone(),
        }
    }
}

#[factory(Schedule)]
pub struct ScheduleFactory;

impl ScheduleFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<Schedule> {
        create!(Schedule {
            server: Server::factory(),
            name: fake.words(2),
            cron_minute: "0",
            cron_hour: "4",
            cron_day_of_month: "*",
            cron_month: "*",
            cron_day_of_week: "*",
            is_active: true,
        })
    }
}

/// What a task does when its turn comes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum TaskAction {
    /// Types the payload into the console.
    Command,
    /// Sends the payload (`start`, `stop`, `restart` or `kill`) as a power signal.
    Power,
    /// Starts a backup, leaving out the payload's patterns (one per line).
    Backup,
}

/// The power signals a task may send.
pub const POWER_SIGNALS: [&str; 4] = ["start", "stop", "restart", "kill"];

/// One step of a schedule's run.
#[model]
pub struct Task {
    pub id: u64,
    pub schedule_id: u64,
    pub sequence_id: i32,
    pub action: TaskAction,
    #[default]
    pub payload: String,
    #[default]
    pub time_offset: i32,
    #[default]
    pub is_queued: bool,
    #[default]
    pub continue_on_failure: bool,
    /// How many of the backups this task made stay, for a backup task.
    pub keep: Option<i32>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    #[belongs_to]
    pub schedule: BelongsTo<Schedule>,
}

impl TaskAction {
    /// What someone needs to add or change a task that does this, besides `schedule.update`.
    pub fn permission(self, payload: &str) -> Option<Permission> {
        match self {
            Self::Command => Some(Permission::ControlConsole),
            Self::Backup => Some(Permission::BackupCreate),
            Self::Power => match payload.trim() {
                "start" => Some(Permission::ControlStart),
                "stop" | "kill" => Some(Permission::ControlStop),
                "restart" => Some(Permission::ControlRestart),
                _ => None,
            },
        }
    }
}

#[factory(Task)]
pub struct TaskFactory;

impl TaskFactory {
    fn definition(_fake: &mut Faker) -> impl IntoCreate<Task> {
        create!(Task {
            schedule: Schedule::factory(),
            sequence_id: 1,
            action: TaskAction::Command,
            payload: "say hello",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cron(expression: &str) -> Cron {
        let fields: Vec<&str> = expression.split(' ').collect();
        Cron {
            minute: fields[0].to_owned(),
            hour: fields[1].to_owned(),
            day_of_month: fields[2].to_owned(),
            month: fields[3].to_owned(),
            day_of_week: fields[4].to_owned(),
        }
    }

    fn at(time: &str) -> Timestamp {
        time.parse().unwrap()
    }

    #[test]
    fn finds_the_next_run() {
        let next = cron("*/15 4 * * 1-5").next_after(at("2026-12-18T04:20:00Z"));
        assert_eq!(next, Some(at("2026-12-18T04:30:00Z")));
        // Friday the 18th is the last weekday; Monday the 21st is next.
        let next = cron("0 4 * * 1-5").next_after(at("2026-12-18T05:00:00Z"));
        assert_eq!(next, Some(at("2026-12-21T04:00:00Z")));
        assert_eq!(
            cron("0 0 * * *").next_after(at("2026-12-18T00:00:00Z")),
            Some(at("2026-12-19T00:00:00Z")),
        );
    }

    #[test]
    fn rejects_what_isnt_cron() {
        assert_eq!(cron("61 * * * *").next_after(at("2026-12-18T00:00:00Z")), None);
        assert_eq!(cron("nope * * * *").next_after(at("2026-12-18T00:00:00Z")), None);
        let mut smuggled = cron("* * * * *");
        smuggled.day_of_week = "* Asia/Tokyo".to_owned();
        assert_eq!(smuggled.next_after(at("2026-12-18T00:00:00Z")), None);
    }
}
