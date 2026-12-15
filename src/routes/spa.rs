use laravel::prelude::*;

use crate::http::handlers::{meta, openapi};
use crate::http::middleware::accept_json;

/// The API the SPA talks to. It lives in the `web` group so it gets the session and CSRF protection.
pub fn routes(route: &mut Router) {
    route.prefix("/api/v1").middleware(accept_json).group(|route| {
        route.get("/meta", meta::show);
        route.get("/openapi.json", openapi::show);
    });
}
