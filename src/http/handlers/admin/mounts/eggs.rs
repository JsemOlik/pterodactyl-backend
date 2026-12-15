use laravel::prelude::*;
use utoipa::ToSchema;

use super::{MountResource, find};
use crate::models::{Egg, Mount};

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct MountEggs {
    /// The full list; ones left out are removed.
    #[validate(bail, max_items(500), each(exists(Egg::id)))]
    ids: Vec<u64>,
}

/// Choose the eggs whose servers may use the mount.
#[utoipa::path(
    put,
    path = "/api/v1/admin/mounts/{mount}/eggs", operation_id = "setMountEggs",
    tag = "admin",
    params(("mount" = u64, Path)),
    request_body = MountEggs,
    responses((status = 200, body = MountResource), (status = 404), (status = 422))
)]
pub async fn update(mount: Mount, Valid(input): Valid<MountEggs>) -> laravel::Result<Json<MountResource>> {
    mount.eggs().sync(&input.ids).await?;

    Ok(Json(find(mount.id).await?))
}
