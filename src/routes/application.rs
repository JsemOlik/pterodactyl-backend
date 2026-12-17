use laravel::auth::Authenticate;
use laravel::prelude::*;

use crate::http::guards::ApplicationKeys;
use crate::http::handlers::application;

/// The old panel's application API, under `/api/application`, kept for billing panels and other tools.
pub fn routes(route: &mut Router) {
    // `wings configure` calls this with a deploy key, so it checks its keys itself.
    route.get(
        "/application/nodes/{node}/configuration",
        application::node_configuration::show,
    );

    route
        .prefix("/application")
        .middleware(Authenticate::via::<ApplicationKeys>())
        .group(|route| {
            route.get("/users", application::users::index);
            route.get("/users/external/{external_id}", application::external_users::show);
            route.get("/users/{user}", application::users::show);
            route.post("/users", application::users::store);
            route.patch("/users/{user}", application::users::update);
            route.delete("/users/{user}", application::users::destroy);

            route.get("/locations", application::locations::index);
            route.get("/locations/{location}", application::locations::show);
            route.post("/locations", application::locations::store);
            route.patch("/locations/{location}", application::locations::update);
            route.delete("/locations/{location}", application::locations::destroy);

            route.get("/nodes", application::nodes::index);
            route.get("/nodes/deployable", application::deployable_nodes::index);
            route.get("/nodes/{node}", application::nodes::show);
            route.post("/nodes", application::nodes::store);
            route.patch("/nodes/{node}", application::nodes::update);
            route.delete("/nodes/{node}", application::nodes::destroy);
            route.get("/nodes/{node}/allocations", application::allocations::index);
            route.post("/nodes/{node}/allocations", application::allocations::store);
            route.delete(
                "/nodes/{node}/allocations/{allocation}",
                application::allocations::destroy,
            );

            route.get("/eggs", application::eggs::index);
            route.get("/eggs/{egg}", application::eggs::show);

            route.get("/tags", application::tags::index);
            route.get("/tags/{tag}", application::tags::show);

            route.get("/servers", application::servers::index);
            route.get("/servers/external/{external_id}", application::external_servers::show);
            route.get("/servers/{server}", application::servers::show);
            route.post("/servers", application::servers::store);
            route.patch("/servers/{server}/details", application::server_details::update);
            route.patch("/servers/{server}/build", application::server_build::update);
            route.patch("/servers/{server}/startup", application::server_startup::update);
            route.post("/servers/{server}/suspend", application::server_suspension::store);
            route.post("/servers/{server}/unsuspend", application::server_suspension::destroy);
            route.post("/servers/{server}/reinstall", application::server_reinstall::store);
            route.delete("/servers/{server}", application::servers::destroy);
            route.delete("/servers/{server}/force", application::servers::force_destroy);

            route.get("/servers/{server}/databases", application::databases::index);
            route.get("/servers/{server}/databases/{database}", application::databases::show);
            route.post("/servers/{server}/databases", application::databases::store);
            route.post(
                "/servers/{server}/databases/{database}/reset-password",
                application::database_passwords::store,
            );
            route.delete(
                "/servers/{server}/databases/{database}",
                application::databases::destroy,
            );
        });
}
