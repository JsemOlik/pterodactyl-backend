use std::collections::BTreeSet;

use laravel::db;
use laravel::prelude::*;
use laravel::validation::invalid;
use utoipa::ToSchema;

use super::{EggVariableResource, ordered_variables};
use crate::models::{Egg, EggVariable};

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct VariableOrder {
    /// Every one of the egg's variable IDs, in the new order.
    #[validate(max_items(500))]
    ids: Vec<u64>,
}

/// Reorder an egg's variables.
#[utoipa::path(
    put,
    path = "/api/v1/admin/eggs/{egg}/variables/order", operation_id = "reorderEggVariables",
    tag = "admin",
    params(("egg" = u64, Path)),
    request_body = VariableOrder,
    responses((status = 200, body = Vec<EggVariableResource>), (status = 404), (status = 422))
)]
pub async fn update(egg: Egg, Valid(input): Valid<VariableOrder>) -> laravel::Result<Json<Vec<EggVariableResource>>> {
    let current: BTreeSet<u64> = ordered_variables(egg.id)
        .await?
        .iter()
        .map(|variable| variable.id)
        .collect();
    let given: BTreeSet<u64> = input.ids.iter().copied().collect();
    if given != current || given.len() != input.ids.len() {
        invalid!(ids => "List each of the egg's variables exactly once.");
    }

    db::transaction(async |_| {
        for (position, id) in input.ids.iter().enumerate() {
            EggVariable::query()
                .filter(EggVariable::id.eq(*id))
                .update()
                .sort_order(i32::try_from(position).unwrap_or(i32::MAX))
                .await?;
        }
        Ok(())
    })
    .await?;

    let variables = ordered_variables(egg.id).await?;

    Ok(Json(variables.into_iter().map(EggVariableResource::from).collect()))
}
