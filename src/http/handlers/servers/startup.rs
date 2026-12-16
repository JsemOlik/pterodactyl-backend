use laravel::model::{create, update};
use laravel::prelude::*;
use laravel::validation::{ValidRequest, invalid};
use serde::Serialize;
use utoipa::ToSchema;

use super::with_variables;
use crate::http::server_access::ClientServer;
use crate::models::{DockerImage, Server, ServerVariable};
use crate::permissions::Permission;
use crate::variable_rules;
use crate::wings;

#[derive(Serialize, ToSchema)]
pub struct StartupVariable {
    pub name: String,
    pub description: String,
    pub env_variable: String,
    pub default_value: String,
    pub server_value: String,
    pub is_editable: bool,
    /// Laravel validation rules, like `required|integer|between:1,100`.
    pub rules: String,
}

#[derive(Serialize, ToSchema)]
pub struct Startup {
    /// The variables the user may see.
    pub variables: Vec<StartupVariable>,
    /// The command as it runs, with hidden variables shown as `[hidden]`.
    pub startup_command: String,
    pub raw_startup_command: String,
    /// The images the user may switch between.
    pub docker_images: Vec<DockerImage>,
}

#[utoipa::path(
    get,
    path = "/api/v1/servers/{server}/startup", operation_id = "getMyServerStartup",
    tag = "servers",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    responses((status = 200, body = Startup), (status = 403), (status = 404), (status = 409))
)]
pub async fn index(access: ClientServer) -> laravel::Result<Json<Startup>> {
    access.authorize(Permission::StartupRead)?;

    Ok(Json(startup(&with_variables(access.server.id).await?)))
}

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct UpdateVariable {
    /// The variable's environment name, like `SERVER_JARFILE`.
    #[validate(required)]
    key: String,
    #[serde(default)]
    value: String,
}

/// Change one of the server's variables. It applies the next time the server starts.
#[utoipa::path(
    put,
    path = "/api/v1/servers/{server}/startup/variable", operation_id = "updateMyServerVariable",
    tag = "servers",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    request_body = UpdateVariable,
    responses((status = 200, body = Startup), (status = 403), (status = 404), (status = 409), (status = 422))
)]
pub async fn update(access: ClientServer, input: ValidRequest<UpdateVariable>) -> laravel::Result<Json<Startup>> {
    access.authorize(Permission::StartupUpdate)?;
    let server = with_variables(access.server.id).await?;

    let Some(variable) = server
        .egg
        .variables
        .iter()
        .find(|variable| variable.env_variable == input.key)
    else {
        invalid!(key => "This server has no such variable.");
    };
    if !variable.user_viewable || !variable.user_editable {
        invalid!(key => "This variable can't be changed.");
    }
    if let Err(message) = variable_rules::check(&variable.rules, &variable.name, &input.value) {
        invalid!(value => message);
    }

    let existing = server
        .variables
        .iter()
        .find(|value| value.variable_id == variable.id)
        .cloned();
    let old = existing
        .as_ref()
        .map_or_else(|| variable.default_value.clone(), |value| value.value.clone());
    match existing {
        Some(mut value) => update!(value { value: &input.value }).await?,
        None => {
            create!(ServerVariable {
                server_id: server.id,
                variable_id: variable.id,
                value: &input.value,
            })
            .await?;
        }
    }

    if old != input.value {
        access
            .activity("server:startup.edit", input.request())
            .property("variable", &input.key)
            .property("old", old)
            .property("new", &input.value)
            .log()
            .await?;
    }

    Ok(Json(startup(&with_variables(server.id).await?)))
}

fn startup(server: &Server) -> Startup {
    let values = wings::server::server_variables(server);

    let mut command = server.startup.clone();
    for (variable, value) in &values {
        let shown = if variable.user_viewable {
            value.as_str()
        } else {
            "[hidden]"
        };
        command = command.replace(&format!("{{{{{}}}}}", variable.env_variable), shown);
    }
    let command = command
        .replace("{{SERVER_MEMORY}}", &server.memory.to_string())
        .replace("{{SERVER_IP}}", &server.allocation.ip.to_string())
        .replace("{{SERVER_PORT}}", &server.allocation.port.to_string());

    Startup {
        variables: values
            .into_iter()
            .filter(|(variable, _)| variable.user_viewable)
            .map(|(variable, value)| StartupVariable {
                name: variable.name.clone(),
                description: variable.description.clone(),
                env_variable: variable.env_variable.clone(),
                default_value: variable.default_value.clone(),
                server_value: value,
                is_editable: variable.user_editable,
                rules: variable.rules.clone(),
            })
            .collect(),
        startup_command: command,
        raw_startup_command: server.startup.clone(),
        docker_images: server.egg.docker_images.0.clone(),
    }
}
