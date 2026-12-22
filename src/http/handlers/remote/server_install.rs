use laravel::http::NoContent;
use laravel::model::update;
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::Serialize;

use super::servers::find_on_node;
use crate::models::{Egg, Node, ServerModpack, ServerStatus};
use crate::modpacks::script::Keep;

/// The container and script that install a server.
#[derive(Serialize)]
pub struct InstallScript {
    pub container_image: String,
    pub entrypoint: String,
    pub script: Option<String>,
}

/// The install script, which Wings runs before a server's first start and on reinstall.
pub async fn show(
    Authenticated(node): Authenticated<Node>,
    Params(uuid): Params<String>,
) -> laravel::Result<Json<InstallScript>> {
    let server = find_on_node(&node, &uuid).await?;
    if let Some(modpack) = ServerModpack::first_where(ServerModpack::server_id.eq(server.id)).await? {
        return Ok(Json(InstallScript {
            script: Some(modpack.keep.apply(&modpack.script)),
            container_image: modpack.container,
            entrypoint: "bash".to_owned(),
        }));
    }
    let egg = Egg::find_or_fail(server.egg_id).await?;

    Ok(Json(InstallScript {
        container_image: egg.script_container,
        entrypoint: egg.script_entry,
        script: egg.script_install,
    }))
}

#[laravel::input]
// The route's node-token guard has already checked who sent it.
#[validate(anyone)]
pub struct InstallResult {
    #[validate(required)]
    successful: bool,
    #[serde(default)]
    reinstall: bool,
}

/// Wings reports how an install went. A suspended server stays suspended either way.
pub async fn store(
    Authenticated(node): Authenticated<Node>,
    Params(uuid): Params<String>,
    Valid(result): Valid<InstallResult>,
) -> laravel::Result<NoContent> {
    let mut server = find_on_node(&node, &uuid).await?;

    let status = if server.is_suspended() {
        Some(ServerStatus::Suspended)
    } else if result.successful {
        None
    } else if result.reinstall {
        Some(ServerStatus::ReinstallFailed)
    } else {
        Some(ServerStatus::InstallFailed)
    };

    update!(server {
        status,
        installed_at: Some(Timestamp::now()),
    })
    .await?;
    if result.successful {
        ServerModpack::query()
            .filter(ServerModpack::server_id.eq(server.id))
            .update()
            .keep(Keep::Pack)
            .await?;
    }

    Ok(NoContent)
}
