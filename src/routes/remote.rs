use laravel::auth::Authenticate;
use laravel::prelude::*;

use crate::http::guards::{DeployKeys, NodeTokens};
use crate::http::handlers::{application, remote};

/// Routes Wings calls on the panel, under `/api/remote`, and the one `wings configure` calls under
/// `/api/application`.
pub fn routes(route: &mut Router) {
    route
        .prefix("/remote")
        .middleware(Authenticate::via::<NodeTokens>())
        .group(|route| {
            route.get("/servers", remote::servers::index);
            route.post("/servers/reset", remote::servers_reset::store);
            route.get("/servers/{uuid}", remote::servers::show);
            route.get("/servers/{uuid}/install", remote::server_install::show);
            route.post("/servers/{uuid}/install", remote::server_install::store);
            route.post("/servers/{uuid}/transfer/success", remote::transfers::success);
            route.post("/servers/{uuid}/transfer/failure", remote::transfers::failure);
            route.post("/sftp/auth", remote::sftp_auth::store);
            route.post("/activity", remote::activity::store);
            route.get("/backups/{uuid}", remote::backup_uploads::show);
            route.post("/backups/{uuid}", remote::backups::store);
            route.post("/backups/{uuid}/restore", remote::backups::restore);
        });

    route
        .prefix("/application")
        .middleware(Authenticate::via::<DeployKeys>())
        .group(|route| {
            route.get("/nodes/{node}/configuration", application::node_configuration::show);
        });
}
