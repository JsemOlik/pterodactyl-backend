use laravel::prelude::*;
use utoipa::ToSchema;

use super::{MountResource, find};
use crate::models::{Mount, Node};

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct MountNodes {
    /// The full list; ones left out are removed.
    #[validate(bail, max_items(500), each(exists(Node::id)))]
    ids: Vec<u64>,
}

/// Choose the nodes the mount exists on. Each node's Wings allows the mount's source once its configuration is updated.
#[utoipa::path(
    put,
    path = "/api/v1/admin/mounts/{mount}/nodes", operation_id = "setMountNodes",
    tag = "admin",
    params(("mount" = u64, Path)),
    request_body = MountNodes,
    responses((status = 200, body = MountResource), (status = 404), (status = 422))
)]
pub async fn update(mount: Mount, Valid(input): Valid<MountNodes>) -> laravel::Result<Json<MountResource>> {
    mount.nodes().sync(&input.ids).await?;

    Ok(Json(find(mount.id).await?))
}
