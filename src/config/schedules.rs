use laravel::config::Section;

/// Limits on schedules. The variable name is the PHP panel's.
#[derive(Debug, Clone, Section)]
pub struct Schedules {
    /// How many tasks one schedule may have.
    #[env("PTERODACTYL_PER_SCHEDULE_TASK_LIMIT", default = 10)]
    pub task_limit: u64,
}
