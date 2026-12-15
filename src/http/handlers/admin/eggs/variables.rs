use laravel::http::NoContent;
use laravel::model::{create, update};
use laravel::prelude::*;
use laravel::validation::invalid;
use utoipa::ToSchema;

use super::EggVariableResource;
use crate::models::{Egg, EggVariable};
use crate::ptdl::check_env_variable;

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct VariableInput {
    #[validate(required, max_length(191))]
    name: String,
    #[validate(max_length(10000))]
    description: Option<String>,
    /// Like `SERVER_JARFILE`. Names the panel sets itself, like `SERVER_PORT`, are refused.
    #[validate(required, max_length(191))]
    env_variable: String,
    #[validate(max_length(10000))]
    default_value: Option<String>,
    user_viewable: bool,
    user_editable: bool,
    /// Laravel-style rules, like `required|string|max:20`.
    #[validate(max_length(2000))]
    rules: Option<String>,
}

impl VariableInput {
    async fn env_variable(&self, egg: &Egg, ignore: Option<u64>) -> laravel::Result<String> {
        let name = self.env_variable.trim().to_owned();
        if let Err(message) = check_env_variable(&name) {
            invalid!(env_variable => message);
        }

        let taken = EggVariable::query()
            .filter(EggVariable::egg_id.eq(egg.id) & EggVariable::env_variable.eq(&name))
            .when_some(ignore, |query, id| query.filter(EggVariable::id.ne(id)))
            .exists()
            .await?;
        if taken {
            invalid!(env_variable => "The egg already has this variable.");
        }

        Ok(name)
    }
}

/// Add a variable to the end of the egg's list.
#[utoipa::path(
    post,
    path = "/api/v1/admin/eggs/{egg}/variables", operation_id = "createEggVariable",
    tag = "admin",
    params(("egg" = u64, Path)),
    request_body = VariableInput,
    responses((status = 201, body = EggVariableResource), (status = 404), (status = 422))
)]
pub async fn store(
    egg: Egg,
    Valid(input): Valid<VariableInput>,
) -> laravel::Result<(StatusCode, Json<EggVariableResource>)> {
    let env_variable = input.env_variable(&egg, None).await?;
    let last: Option<i32> = EggVariable::query()
        .filter(EggVariable::egg_id.eq(egg.id))
        .max(EggVariable::sort_order)
        .await?;

    let variable = create!(EggVariable {
        egg_id: egg.id,
        name: input.name.trim(),
        description: input.description.unwrap_or_default(),
        env_variable,
        default_value: input.default_value.unwrap_or_default(),
        user_viewable: input.user_viewable,
        user_editable: input.user_editable,
        rules: input.rules.unwrap_or_default(),
        sort_order: last.map_or(0, |last| last + 1),
    })
    .await?;

    Ok((StatusCode::CREATED, Json(EggVariableResource::from(variable))))
}

#[utoipa::path(
    put,
    path = "/api/v1/admin/eggs/{egg}/variables/{egg_variable}", operation_id = "updateEggVariable",
    tag = "admin",
    params(("egg" = u64, Path), ("egg_variable" = u64, Path)),
    request_body = VariableInput,
    responses((status = 200, body = EggVariableResource), (status = 404), (status = 422))
)]
pub async fn update(
    egg: Egg,
    mut variable: EggVariable,
    Valid(input): Valid<VariableInput>,
) -> laravel::Result<Json<EggVariableResource>> {
    belongs_to(&variable, &egg)?;
    let env_variable = input.env_variable(&egg, Some(variable.id)).await?;

    update!(variable {
        name: input.name.trim(),
        description: input.description.unwrap_or_default(),
        env_variable,
        default_value: input.default_value.unwrap_or_default(),
        user_viewable: input.user_viewable,
        user_editable: input.user_editable,
        rules: input.rules.unwrap_or_default(),
    })
    .await?;

    Ok(Json(EggVariableResource::from(variable)))
}

#[utoipa::path(
    delete,
    path = "/api/v1/admin/eggs/{egg}/variables/{egg_variable}", operation_id = "deleteEggVariable",
    tag = "admin",
    params(("egg" = u64, Path), ("egg_variable" = u64, Path)),
    responses((status = 204), (status = 404))
)]
pub async fn destroy(egg: Egg, variable: EggVariable) -> laravel::Result<NoContent> {
    belongs_to(&variable, &egg)?;
    EggVariable::query()
        .filter(EggVariable::id.eq(variable.id))
        .delete()
        .await?;

    Ok(NoContent)
}

fn belongs_to(variable: &EggVariable, egg: &Egg) -> laravel::Result<()> {
    if variable.egg_id == egg.id {
        Ok(())
    } else {
        Err(laravel::abort(404))
    }
}
