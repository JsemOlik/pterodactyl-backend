use laravel::config::Section;

/// Whether server owners can make databases, and where. The variable names are the PHP panel's.
#[derive(Debug, Clone, Section)]
pub struct Databases {
    /// Users can make databases for their servers.
    #[env("PTERODACTYL_CLIENT_DATABASES_ENABLED", default = true)]
    pub enabled: bool,
    /// A server whose node has no database host of its own may use any host.
    #[env("PTERODACTYL_CLIENT_DATABASES_ALLOW_RANDOM", default = true)]
    pub allow_random: bool,
}
