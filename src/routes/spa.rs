use laravel::prelude::*;

use crate::http::handlers::{account, auth, meta, openapi};
use crate::http::middleware::{AuthenticateSessionOrKey, accept_json, session_only};

/// The API the SPA talks to. It lives in the `web` group so it gets the session and CSRF protection. Most of it also
/// takes an account API key (`Authorization: Bearer ptlc_…`).
pub fn routes(route: &mut Router) {
    route.prefix("/api/v1").middleware(accept_json).group(|route| {
        route.get("/meta", meta::show);
        route.get("/openapi.json", openapi::show);

        route.post("/auth/login", auth::session::store);
        route.post("/auth/login/checkpoint", auth::checkpoint::store);
        route.post("/auth/password/forgot", auth::password::store);
        route.post("/auth/password/reset", auth::password::update);

        route.middleware(AuthenticateSessionOrKey).group(|route| {
            route.get("/account", account::show);
            route.get("/account/activity", account::activity::index);
            route.get("/account/ssh-keys", account::ssh_keys::index);

            route.middleware(session_only).group(|route| {
                route.post("/auth/logout", auth::session::destroy);
                route.put("/account/email", account::email::update);
                route.put("/account/password", account::password::update);
                route.post("/account/two-factor", account::two_factor::store);
                route.put("/account/two-factor", account::two_factor::update);
                route.delete("/account/two-factor", account::two_factor::destroy);
                route.post("/account/ssh-keys", account::ssh_keys::store);
                route.delete("/account/ssh-keys/{id}", account::ssh_keys::destroy);
                route.get("/account/api-keys", account::api_keys::index);
                route.post("/account/api-keys", account::api_keys::store);
                route.delete("/account/api-keys/{identifier}", account::api_keys::destroy);
            });
        });
    });
}
