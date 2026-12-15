use laravel::auth::Authenticate;
use laravel::prelude::*;

use crate::http::handlers::{account, auth, meta, openapi};
use crate::http::middleware::accept_json;

/// The API the SPA talks to. It lives in the `web` group so it gets the session and CSRF protection.
pub fn routes(route: &mut Router) {
    route.prefix("/api/v1").middleware(accept_json).group(|route| {
        route.get("/meta", meta::show);
        route.get("/openapi.json", openapi::show);

        route.post("/auth/login", auth::session::store);
        route.post("/auth/login/checkpoint", auth::checkpoint::store);
        route.post("/auth/password/forgot", auth::password::store);
        route.post("/auth/password/reset", auth::password::update);

        route.middleware(Authenticate).group(|route| {
            route.post("/auth/logout", auth::session::destroy);
            route.get("/account", account::show);
            route.put("/account/email", account::email::update);
            route.put("/account/password", account::password::update);
            route.get("/account/activity", account::activity::index);
            route.get("/account/ssh-keys", account::ssh_keys::index);
            route.post("/account/ssh-keys", account::ssh_keys::store);
            route.delete("/account/ssh-keys/{id}", account::ssh_keys::destroy);
            route.post("/account/two-factor", account::two_factor::store);
            route.put("/account/two-factor", account::two_factor::update);
            route.delete("/account/two-factor", account::two_factor::destroy);
        });
    });
}
