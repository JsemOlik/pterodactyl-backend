use laravel::prelude::*;

use super::ordered_variables;
use crate::models::{Egg, Tag};
use crate::ptdl;

/// The egg as a `PTDL_v2` egg file, to share or to import into another panel.
#[utoipa::path(
    get,
    path = "/api/v1/admin/eggs/{egg}/export", operation_id = "exportEgg",
    tag = "admin",
    params(("egg" = u64, Path)),
    responses((status = 200, body = Object, description = "A PTDL_v2 egg file"), (status = 404))
)]
pub async fn show(egg: Egg) -> laravel::Result<Json<serde_json::Value>> {
    let variables = ordered_variables(egg.id).await?;
    let tags: Vec<Tag> = egg.tags().get().await?;

    Ok(Json(ptdl::export(&egg, &variables, &tags)))
}
