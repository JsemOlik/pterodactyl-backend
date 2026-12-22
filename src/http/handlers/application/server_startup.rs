use std::collections::HashMap;

use laravel::auth::Authenticated;
use laravel::db;
use laravel::model::update;
use laravel::prelude::*;
use laravel::validation::{Sometimes, ValidatesRequest};
use serde_json::{Map, Value};

use super::servers::environment;
use super::users::ShowQuery;
use crate::http::fractal::{Fractal, may_write, transformers, write_include};
use crate::http::guards::ApplicationCaller;
use crate::models::{Egg, EggVariable, Resource, Server, ServerModpack, ServerVariable};
use crate::servers;
use crate::variable_rules::resolve_environment;

#[laravel::input]
pub struct UpdateStartup {
    #[validate(required)]
    startup: Sometimes<String>,
    /// Values for the egg's variables, by name. Those left out keep their values.
    environment: Sometimes<Map<String, Value>>,
    #[validate(required, exists(Egg::id))]
    egg: Sometimes<u64>,
    #[validate(required, max_length(191), regex(r"\A~?[\w./\-:@ ]*\z"))]
    image: Sometimes<String>,
    /// Left out, the egg's install script runs again: the old panel turned it off only when asked each time.
    skip_scripts: Sometimes<bool>,
    include: Option<String>,
}

impl ValidatesRequest for UpdateStartup {
    async fn authorize(request: &Request) -> laravel::Result<bool> {
        may_write(request, Resource::Servers).await
    }
}

/// Change a server's startup command, image, egg and variables. A new egg keeps the values of the variables it
/// shares with the old one.
pub async fn update(
    Authenticated(caller): Authenticated<ApplicationCaller>,
    mut server: Server,
    Query(query): Query<ShowQuery>,
    Valid(input): Valid<UpdateStartup>,
) -> laravel::Result<Json<Value>> {
    let egg_id = input.egg.present().copied().unwrap_or(server.egg_id);
    let egg = Egg::query()
        .filter(Egg::id.eq(egg_id))
        .with(Egg::variables)
        .first_or_fail()
        .await?;
    let mut variables = egg.variables.to_vec();
    variables.sort_by_key(|variable| (variable.sort_order, variable.id));

    let current = current_values(&server).await?;
    let sent = input.environment.present().map(environment).unwrap_or_default();
    let values = resolve_environment(
        &variables,
        &sent,
        |variable| {
            current
                .get(&variable.env_variable)
                .cloned()
                .unwrap_or_else(|| variable.default_value.clone())
        },
        |_| true,
    )?;

    let old_egg = server.egg_id;
    db::transaction(async |_| {
        update!(server {
            egg_id: egg.id,
            startup: input
                .startup
                .present()
                .cloned()
                .unwrap_or_else(|| server.startup.clone()),
            image: input.image.present().cloned().unwrap_or_else(|| server.image.clone()),
            skip_scripts: input.skip_scripts.present().copied().unwrap_or(false),
        })
        .await?;
        // The pack's start command and install script were for the old one.
        if egg.id != old_egg {
            ServerModpack::query()
                .filter(ServerModpack::server_id.eq(server.id))
                .delete()
                .await?;
        }
        servers::save_variables(server.id, &values).await
    })
    .await?;
    servers::sync(&server).await?;

    // The old panel left `extensions` out of this one.
    let fractal = Fractal::new(
        caller,
        write_include(query.include.as_deref(), input.include.as_deref()),
    );
    let mut rendered = transformers::servers(&fractal, "", vec![server]).await?;
    Ok(Json(rendered.remove(0)))
}

/// The server's variable values, by environment variable name.
async fn current_values(server: &Server) -> laravel::Result<HashMap<String, String>> {
    let values = ServerVariable::query()
        .filter(ServerVariable::server_id.eq(server.id))
        .get()
        .await?;
    let ids: Vec<u64> = values.iter().map(|value| value.variable_id).collect();
    let names: HashMap<u64, String> = EggVariable::query()
        .filter(EggVariable::id.is_in(ids))
        .get()
        .await?
        .into_iter()
        .map(|variable| (variable.id, variable.env_variable))
        .collect();

    Ok(values
        .into_iter()
        .filter_map(|value| Some((names.get(&value.variable_id)?.clone(), value.value)))
        .collect())
}
