use laravel::config::cors::{Allowed, Cors};
use laravel::config::{self, Env};
use laravel::time::ToSpan;

/// The SPA is normally served same-origin (Vite proxy or reverse proxy), so cross-origin access is only
/// opened for the configured frontend, with credentials so the session cookie is sent.
#[config::section]
fn cors(env: &Env) -> Cors {
    let frontend = env
        .get::<String>("FRONTEND_URL")
        .unwrap_or_else(|| "http://localhost:3000".to_owned());

    Cors {
        paths: vec!["api/v1/*".to_owned()],
        methods: Allowed::Any,
        origins: Allowed::only([frontend]),
        origin_patterns: Vec::new(),
        headers: Allowed::Any,
        exposed_headers: Vec::new(),
        max_age: Some(0.seconds().into()),
        credentials: true,
    }
}
