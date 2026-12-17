use laravel::config::Section;

/// How often backups may be made.
#[derive(Debug, Clone, Section)]
pub struct Backups {
    /// How many backups a server may start within `throttle_period` seconds.
    #[env("BACKUP_THROTTLE_LIMIT", default = 2)]
    pub throttle_limit: u32,
    /// The window for `throttle_limit`, in seconds. 0 turns the throttle off.
    #[env("BACKUP_THROTTLE_PERIOD", default = 600)]
    pub throttle_period: i64,
}
