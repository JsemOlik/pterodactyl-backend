use laravel::config::Section;

/// Proxies in front of the panel, like Caddy or Cloudflare, whose `X-Forwarded-*` headers are believed. Without
/// them, every request seems to come from the proxy: sign-in throttling, activity logs and API key IP limits all
/// see its address instead of the client's.
#[derive(Debug, Clone, Section)]
pub struct Proxies {
    /// Comma-separated IP addresses or networks, like `172.16.0.0/12,173.245.48.0/20`, or `*` for whichever proxy
    /// connects. Empty trusts none.
    #[env("TRUSTED_PROXIES")]
    pub trusted: Option<String>,
}

impl Proxies {
    pub fn list(&self) -> Vec<&str> {
        self.trusted
            .as_deref()
            .unwrap_or_default()
            .split(',')
            .map(str::trim)
            .filter(|proxy| !proxy.is_empty())
            .collect()
    }
}
