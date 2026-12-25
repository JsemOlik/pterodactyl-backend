use laravel::http::middleware::{LimitBody, Throttle};
use laravel::prelude::*;

use crate::http::handlers::{account, admin, auth, branding, invites, meta, openapi, servers};
use crate::http::middleware::{
    AuthenticateSessionOrKey, accept_json, admin_area, not_impersonating, session_only, two_factor_policy,
};
use crate::models::Area;

/// The API the SPA talks to. It lives in the `web` group so it gets the session and CSRF protection. Most of it also
/// takes an account API key (`Authorization: Bearer ptlc_…`).
pub fn routes(route: &mut Router) {
    route.prefix("/api/v1").middleware(accept_json).group(|route| {
        route.get("/meta", meta::show);
        route.get("/branding/{file}", branding::show);
        route.get("/openapi.json", openapi::show);

        route.post("/auth/login", auth::session::store);
        route.post("/auth/login/checkpoint", auth::checkpoint::store);
        route.post("/auth/login/passkey/options", auth::passkey::options::store);
        route.post("/auth/login/passkey", auth::passkey::store);
        route.post("/auth/password/forgot", auth::password::store);
        route.post("/auth/password/reset", auth::password::update);

        route
            .get("/invites/{token}", invites::show)
            .middleware(Throttle::per(60, 1.minute()).bucket("invite"));
        route
            .post("/invites/{token}/account", invites::store)
            .middleware(Throttle::per(20, 10.minutes()).bucket("invite-account"));

        route.middleware(AuthenticateSessionOrKey).group(|route| {
            route.get("/account", account::show);
            route.get("/account/activity", account::activity::index);
            route.get("/account/ssh-keys", account::ssh_keys::index);
            route.get("/account/alerts", account::alerts::show);

            route.middleware(session_only).group(|route| {
                route.post("/auth/logout", auth::session::destroy);
                route.delete("/auth/impersonation", auth::impersonation::destroy);
                route.put("/account/alerts", account::alerts::update);
                route.get("/account/passkeys", account::passkeys::index);
                route.get("/account/api-keys", account::api_keys::index);

                route.middleware(not_impersonating).group(|route| {
                    route
                        .post("/invites/{token}/accept", invites::accept)
                        .middleware(Throttle::per(20, 10.minutes()).bucket("invite-accept"));
                    route.put("/account/email", account::email::update);
                    route.put("/account/password", account::password::update);
                    route.post("/account/two-factor", account::two_factor::store);
                    route.put("/account/two-factor", account::two_factor::update);
                    route.delete("/account/two-factor", account::two_factor::destroy);
                    route.post("/account/passkeys/options", account::passkeys::options::store);
                    route.post("/account/passkeys", account::passkeys::store);
                    route.delete("/account/passkeys/{id}", account::passkeys::destroy);
                    route.post("/account/ssh-keys", account::ssh_keys::store);
                    route.delete("/account/ssh-keys/{id}", account::ssh_keys::destroy);
                    route.post("/account/api-keys", account::api_keys::store);
                    route.delete("/account/api-keys/{identifier}", account::api_keys::destroy);
                });
            });
        });

        // The account routes above stay open to users who still have to set up two-factor authentication.
        let authenticated = (AuthenticateSessionOrKey, two_factor_policy);
        route.middleware(authenticated).group(|route| {
            route.get("/servers", servers::index);
            route.get("/updates", servers::updates::index);
            route
                .post("/servers/{server}/updates/check", servers::updates::store)
                .middleware(Throttle::per(60, 10.minutes()).bucket("update-check"));
            route.get("/servers/{server}", servers::show);
            route.patch("/servers/{server}", servers::update);
            route.post("/servers/{server}/icon", servers::icon::store);
            route.delete("/servers/{server}/icon", servers::icon::destroy);
            route.get("/servers/{server}/icon/{file}", servers::icon::show);
            route.get("/servers/{server}/websocket", servers::websocket::show);
            route.get("/servers/{server}/resources", servers::resources::show);
            route.get("/servers/{server}/connection", servers::connection::show);
            route.post("/servers/{server}/connection/password", servers::connection::reveal);
            route.put("/servers/{server}/connection/password", servers::connection::update);
            route.get("/servers/{server}/players", servers::players::show);
            route.get("/servers/{server}/players/lists", servers::players::lists::show);
            route.get("/servers/{server}/players/history", servers::players::history::show);
            route.post("/servers/{server}/players/actions", servers::players::actions::store);
            route.get("/servers/{server}/stats", servers::stats::show);
            route.get("/servers/{server}/crash", servers::crash::show);
            route.get("/servers/{server}/performance", servers::performance::show);
            route.put("/servers/{server}/performance", servers::performance::update);
            route
                .post(
                    "/servers/{server}/performance/checks",
                    servers::performance::checks::store,
                )
                .middleware(Throttle::per(20, 1.minute()).bucket("performance-check"));
            route.get("/servers/{server}/activity", servers::activity::index);
            route.post("/servers/{server}/power", servers::power::store);
            route.post("/servers/{server}/command", servers::command::store);
            route.get("/servers/{server}/startup", servers::startup::index);
            route.put("/servers/{server}/startup/variable", servers::startup::update);
            route.put("/servers/{server}/image", servers::image::update);
            route.post("/servers/{server}/reinstall", servers::reinstall::store);
            route.get("/servers/{server}/allocations", servers::allocations::index);
            route.post("/servers/{server}/allocations", servers::allocations::store);
            route.patch(
                "/servers/{server}/allocations/{allocation}",
                servers::allocations::update,
            );
            route.delete(
                "/servers/{server}/allocations/{allocation}",
                servers::allocations::destroy,
            );

            route.get("/servers/{server}/users", servers::subusers::index);
            route
                .post("/servers/{server}/users", servers::subusers::store)
                .middleware(Throttle::per(10, 15.minutes()).bucket("subuser-create"));
            route.get("/servers/{server}/users/{user}", servers::subusers::show);
            route.patch("/servers/{server}/users/{user}", servers::subusers::update);
            route.delete("/servers/{server}/users/{user}", servers::subusers::destroy);

            route.get("/servers/{server}/invites", servers::invites::index);
            route
                .post("/servers/{server}/invites", servers::invites::store)
                .middleware(Throttle::per(20, 15.minutes()).bucket("invite-create"));
            route.delete("/servers/{server}/invites/{invite}", servers::invites::destroy);

            route.get("/servers/{server}/backups", servers::backups::index);
            route.post("/servers/{server}/backups", servers::backups::store);
            route.get("/servers/{server}/backups/{backup}", servers::backups::show);
            route.delete("/servers/{server}/backups/{backup}", servers::backups::destroy);
            route.put(
                "/servers/{server}/backups/{backup}/lock",
                servers::backups::lock::update,
            );
            route.delete(
                "/servers/{server}/backups/{backup}/lock",
                servers::backups::lock::destroy,
            );
            route.get(
                "/servers/{server}/backups/{backup}/download",
                servers::backups::download::show,
            );
            route.post(
                "/servers/{server}/backups/{backup}/restore",
                servers::backups::restore::store,
            );

            route.get("/servers/{server}/databases", servers::databases::index);
            route
                .post("/servers/{server}/databases", servers::databases::store)
                .middleware(Throttle::per(5, 1.minutes()).bucket("database-create"));
            route.delete("/servers/{server}/databases/{database}", servers::databases::destroy);
            route.post(
                "/servers/{server}/databases/{database}/password",
                servers::databases::password::store,
            );

            route.get("/servers/{server}/schedules", servers::schedules::index);
            route
                .post("/servers/{server}/schedules", servers::schedules::store)
                .middleware(Throttle::per(10, 1.minutes()).bucket("schedule-create"));
            route.get("/servers/{server}/schedules/{schedule}", servers::schedules::show);
            route.patch("/servers/{server}/schedules/{schedule}", servers::schedules::update);
            route.delete("/servers/{server}/schedules/{schedule}", servers::schedules::destroy);
            route.post(
                "/servers/{server}/schedules/{schedule}/run",
                servers::schedules::run::store,
            );
            route.post(
                "/servers/{server}/schedules/{schedule}/tasks",
                servers::schedules::tasks::store,
            );
            route.patch(
                "/servers/{server}/schedules/{schedule}/tasks/{task}",
                servers::schedules::tasks::update,
            );
            route.delete(
                "/servers/{server}/schedules/{schedule}/tasks/{task}",
                servers::schedules::tasks::destroy,
            );

            route.prefix("/servers/{server}/addons").group(|route| {
                route.get("/", servers::addons::index);
                route
                    .post("/", servers::addons::store)
                    // Updating everything at once takes one for each plugin or mod.
                    .middleware(Throttle::per(200, 10.minutes()).bucket("addon-install"));
                route.get("/environment", servers::addons::environment::show);
                route.get("/installed", servers::addons::installed::index);
                route.delete("/installed/{folder}/{file}", servers::addons::installed::destroy);
                route.get("/{provider}/{project}/versions", servers::addons::versions::index);
            });

            route.prefix("/servers/{server}/worlds").group(|route| {
                route.get("/", servers::worlds::index);
                route.post("/", servers::worlds::store);
                route.post("/delete", servers::worlds::destroy);
                route.put("/active", servers::worlds::active::update);
                route.post("/reset", servers::worlds::active::reset);
                route.post("/export", servers::worlds::archives::store);
                route.post("/import", servers::worlds::archives::import);
            });

            route.get("/servers/{server}/modpacks", servers::modpacks::index);
            route.get(
                "/servers/{server}/modpacks/{provider}/{project}/versions",
                servers::modpacks::versions::index,
            );
            route.get("/servers/{server}/modpack", servers::modpacks::installed::show);
            route
                .post("/servers/{server}/modpack", servers::modpacks::installed::store)
                .middleware(Throttle::per(10, 10.minutes()).bucket("modpack-install"));
            route.delete("/servers/{server}/modpack", servers::modpacks::installed::destroy);

            route.prefix("/servers/{server}/files").group(|route| {
                route.get("/list", servers::files::index);
                route
                    .get("/search", servers::files::search::index)
                    .middleware(Throttle::per(30, 1.minutes()).bucket("file-search"));
                route.get("/contents", servers::files::contents::show);
                // The editor opens files of up to 4 MiB.
                route
                    .post("/write", servers::files::contents::update)
                    .middleware(LimitBody::megabytes(5));
                route.get("/download", servers::files::download::show);
                route.get("/upload", servers::files::upload::show);
                route.post("/create-folder", servers::files::folders::store);
                route.put("/rename", servers::files::rename::update);
                route.post("/copy", servers::files::copy::store);
                route.post("/delete", servers::files::delete::store);
                route.post("/compress", servers::files::archives::store);
                route.post("/decompress", servers::files::extract::store);
                route.post("/chmod", servers::files::chmod::update);
                route
                    .post("/pull", servers::files::pull::store)
                    .middleware(Throttle::per(5, 10.minutes()).bucket("file-pull"));
            });

            route.prefix("/admin").group(|route| {
                route.middleware(admin_area(Area::Users)).group(|route| {
                    route.get("/users", admin::users::index);
                    route.post("/users", admin::users::store);
                    route.get("/users/{user}", admin::users::show);
                    route.put("/users/{user}", admin::users::update);
                    route.delete("/users/{user}", admin::users::destroy);
                    route.delete("/users/{user}/two-factor", admin::users::two_factor::destroy);
                });

                route.middleware(admin_area(Area::Settings)).group(|route| {
                    route.get("/settings", admin::settings::show);
                    route.put("/settings/general", admin::settings::general::update);
                    route.put("/settings/security", admin::settings::security::update);
                    route.put("/settings/integrations", admin::settings::integrations::update);
                    route.put("/settings/mail", admin::settings::mail::update);
                    route.post("/settings/logo", admin::settings::logo::store);
                    route.delete("/settings/logo", admin::settings::logo::destroy);
                    route
                        .post("/settings/mail/test", admin::settings::test_email::store)
                        .middleware(Throttle::per(5, 1.minutes()).bucket("test-email"));
                });

                route.middleware(admin_area(Area::Root)).group(|route| {
                    route.get("/roles", admin::roles::index);
                    route.post("/roles", admin::roles::store);
                    route.get("/roles/{admin_role}", admin::roles::show);
                    route.put("/roles/{admin_role}", admin::roles::update);
                    route.delete("/roles/{admin_role}", admin::roles::destroy);

                    route
                        .post("/users/{user}/impersonation", admin::users::impersonation::store)
                        .middleware(session_only);

                    route.get("/application-keys", admin::application_keys::index);
                    route
                        .post("/application-keys", admin::application_keys::store)
                        .middleware(not_impersonating);
                    route.delete("/application-keys/{identifier}", admin::application_keys::destroy);
                });

                route.middleware(admin_area(Area::Locations)).group(|route| {
                    route.get("/locations", admin::locations::index);
                    route.post("/locations", admin::locations::store);
                    route.get("/locations/{location}", admin::locations::show);
                    route.put("/locations/{location}", admin::locations::update);
                    route.delete("/locations/{location}", admin::locations::destroy);
                });

                route.middleware(admin_area(Area::Nodes)).group(|route| {
                    route.get("/nodes", admin::nodes::index);
                    route.post("/nodes", admin::nodes::store);
                    route.get("/nodes/status", admin::nodes::status::index);
                    route.get("/nodes/{node}", admin::nodes::show);
                    route.put("/nodes/{node}", admin::nodes::update);
                    route.delete("/nodes/{node}", admin::nodes::destroy);
                    route.get(
                        "/nodes/{node}/system-information",
                        admin::nodes::system_information::show,
                    );
                    route.get("/nodes/{node}/stats", admin::nodes::stats::show);
                    route.get("/nodes/{node}/servers", admin::nodes::servers::index);
                    route.get("/nodes/{node}/allocations", admin::nodes::allocations::index);
                    route.post("/nodes/{node}/allocations", admin::nodes::allocations::store);
                    route.delete("/nodes/{node}/allocations", admin::nodes::allocations::batch::destroy);
                    route.get("/nodes/{node}/allocations/ips", admin::nodes::allocations::ips::index);
                    route.put(
                        "/nodes/{node}/allocations/{allocation}",
                        admin::nodes::allocations::update,
                    );
                    route.delete(
                        "/nodes/{node}/allocations/{allocation}",
                        admin::nodes::allocations::destroy,
                    );
                    // Both hand out or replace the node's secret token.
                    route.middleware(session_only).group(|route| {
                        route.post("/nodes/{node}/deploy-key", admin::nodes::deploy_key::store);
                        route.get("/nodes/{node}/configuration", admin::nodes::configuration::show);
                        route.put("/nodes/{node}/token", admin::nodes::token::update);
                    });
                });

                route.middleware(admin_area(Area::Eggs)).group(|route| {
                    route.get("/tags", admin::tags::index);
                    route.post("/tags", admin::tags::store);
                    route.put("/tags/{tag}", admin::tags::update);
                    route.delete("/tags/{tag}", admin::tags::destroy);
                    route.get("/eggs", admin::eggs::index);
                    route.post("/eggs", admin::eggs::store);
                    route.post("/eggs/import", admin::eggs::import::store);
                    route.get("/eggs/catalog", admin::eggs::catalog::index);
                    route.get("/eggs/catalog/managed", admin::eggs::catalog::managed);
                    route.post("/eggs/catalog/refresh", admin::eggs::catalog::refresh);
                    route.post("/eggs/catalog/import", admin::eggs::catalog::import);
                    route.get("/eggs/{egg}", admin::eggs::show);
                    route.put("/eggs/{egg}", admin::eggs::update);
                    route.delete("/eggs/{egg}", admin::eggs::destroy);
                    route.put("/eggs/{egg}/import", admin::eggs::import::update);
                    route.get("/eggs/{egg}/export", admin::eggs::export::show);
                    route.post("/eggs/{egg}/variables", admin::eggs::variables::store);
                    route.put("/eggs/{egg}/variables/order", admin::eggs::variable_order::update);
                    route.put("/eggs/{egg}/variables/{egg_variable}", admin::eggs::variables::update);
                    route.delete("/eggs/{egg}/variables/{egg_variable}", admin::eggs::variables::destroy);
                });

                route.middleware(admin_area(Area::Servers)).group(|route| {
                    route.get("/servers", admin::servers::index);
                    route.post("/servers", admin::servers::store);
                    route.get("/servers/{server}", admin::servers::show);
                    route.patch("/servers/{server}", admin::servers::update);
                    route.delete("/servers/{server}", admin::servers::destroy);
                    route.put("/servers/{server}/build", admin::servers::build::update);
                    route.put("/servers/{server}/startup", admin::servers::startup::update);
                    route.put("/servers/{server}/suspension", admin::servers::suspension::store);
                    route.delete("/servers/{server}/suspension", admin::servers::suspension::destroy);
                    route.post("/servers/{server}/reinstall", admin::servers::reinstall::store);
                    route.post("/servers/{server}/transfer", admin::servers::transfer::store);
                    route.delete("/servers/{server}/transfer", admin::servers::transfer::destroy);
                });

                route.middleware(admin_area(Area::DatabaseHosts)).group(|route| {
                    route.get("/database-hosts", admin::database_hosts::index);
                    route.post("/database-hosts", admin::database_hosts::store);
                    route.get("/database-hosts/{database_host}", admin::database_hosts::show);
                    route.put("/database-hosts/{database_host}", admin::database_hosts::update);
                    route.delete("/database-hosts/{database_host}", admin::database_hosts::destroy);
                });

                route.middleware(admin_area(Area::Mounts)).group(|route| {
                    route.get("/mounts", admin::mounts::index);
                    route.post("/mounts", admin::mounts::store);
                    route.get("/mounts/{mount}", admin::mounts::show);
                    route.put("/mounts/{mount}", admin::mounts::update);
                    route.delete("/mounts/{mount}", admin::mounts::destroy);
                    route.put("/mounts/{mount}/eggs", admin::mounts::eggs::update);
                    route.put("/mounts/{mount}/nodes", admin::mounts::nodes::update);
                });
            });
        });
    });
}
