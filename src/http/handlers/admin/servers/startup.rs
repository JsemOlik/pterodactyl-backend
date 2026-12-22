use std::collections::HashMap;

use laravel::db;
use laravel::model::update;
use laravel::prelude::*;
use utoipa::ToSchema;

use super::{UpdatedServer, synced};
use crate::models::{Egg, Server, ServerModpack, ServerVariable};
use crate::servers::save_variables;
use crate::variable_rules::resolve_environment;

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct UpdateStartup {
    #[validate(required, max_length(10000))]
    startup: String,
    #[validate(required, max_length(191), regex(r"\A~?[\w.\-/:@ ]+\z"))]
    image: String,
    /// Changing the egg resets every variable to the new egg's defaults, apart from those in `environment`.
    #[validate(required, exists(Egg::id))]
    egg_id: u64,
    #[serde(default)]
    skip_scripts: bool,
    /// New values for the egg's variables, by environment variable name. Missing ones keep their value.
    #[serde(default)]
    environment: HashMap<String, String>,
}

/// Change a server's egg, startup command, Docker image, or variables.
#[utoipa::path(
    put,
    path = "/api/v1/admin/servers/{server}/startup", operation_id = "updateServerStartup",
    tag = "admin",
    params(("server" = u64, Path)),
    request_body = UpdateStartup,
    responses((status = 200, body = UpdatedServer), (status = 404), (status = 422))
)]
pub async fn update(mut server: Server, Valid(input): Valid<UpdateStartup>) -> laravel::Result<Json<UpdatedServer>> {
    let egg = Egg::query()
        .filter(Egg::id.eq(input.egg_id))
        .with(Egg::variables)
        .first_or_fail()
        .await?;
    let mut variables = egg.variables.to_vec();
    variables.sort_by_key(|variable| (variable.sort_order, variable.id));

    let current: HashMap<u64, String> = if egg.id == server.egg_id {
        ServerVariable::query()
            .filter(ServerVariable::server_id.eq(server.id))
            .get()
            .await?
            .into_iter()
            .map(|value| (value.variable_id, value.value))
            .collect()
    } else {
        HashMap::new()
    };
    let values = resolve_environment(
        &variables,
        &input.environment,
        |variable| {
            current
                .get(&variable.id)
                .cloned()
                .unwrap_or_else(|| variable.default_value.clone())
        },
        |_| true,
    )?;

    let old_egg = server.egg_id;
    db::transaction(async |_| {
        update!(server {
            startup: &input.startup,
            image: input.image.trim(),
            egg_id: egg.id,
            skip_scripts: input.skip_scripts,
        })
        .await?;
        // The pack's start command and install script were for the old one.
        if egg.id != old_egg {
            ServerModpack::query()
                .filter(ServerModpack::server_id.eq(server.id))
                .delete()
                .await?;
        }
        save_variables(server.id, &values).await
    })
    .await?;

    Ok(Json(synced(server.id).await?))
}
