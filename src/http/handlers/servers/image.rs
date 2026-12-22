use laravel::model::update;
use laravel::prelude::*;
use laravel::validation::{ValidRequest, invalid};
use utoipa::ToSchema;

use super::{ServerResource, resource};
use crate::http::server_access::ClientServer;
use crate::models::{Egg, ServerModpack};
use crate::permissions::Permission;

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct UpdateImage {
    /// One of the egg's images.
    #[validate(required, max_length(191))]
    docker_image: String,
}

/// Switch to another of the egg's Docker images. It applies the next time the server starts.
#[utoipa::path(
    put,
    path = "/api/v1/servers/{server}/image", operation_id = "updateMyServerImage",
    tag = "servers",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    request_body = UpdateImage,
    responses(
        (status = 200, body = ServerResource),
        (status = 403),
        (status = 404),
        (status = 409, description = "An administrator set an image the egg doesn't list, or a modpack decides it"),
        (status = 422)
    )
)]
pub async fn update(
    mut access: ClientServer,
    input: ValidRequest<UpdateImage>,
) -> laravel::Result<Json<ServerResource>> {
    access.authorize(Permission::StartupDockerImage)?;
    let egg = Egg::find_or_fail(access.server.egg_id).await?;
    let images = &egg.docker_images.0;

    if ServerModpack::first_where(ServerModpack::server_id.eq(access.server.id))
        .await?
        .is_some()
    {
        return Err(laravel::abort_with(
            409,
            "This server runs a modpack, which decides the Java version.",
        ));
    }
    if !images.iter().any(|image| image.image == access.server.image) {
        return Err(laravel::abort_with(
            409,
            "An administrator set this server's image, so it can't be changed here.",
        ));
    }
    if !images.iter().any(|image| image.image == input.docker_image) {
        invalid!(docker_image => "Pick one of the egg's images.");
    }

    let old = access.server.image.clone();
    if old != input.docker_image {
        let server = &mut access.0.server;
        update!(server {
            image: &input.docker_image
        })
        .await?;
        access
            .activity("server:startup.image", input.request())
            .property("old", old)
            .property("new", &input.docker_image)
            .log()
            .await?;
    }

    Ok(Json(resource(&access).await?))
}
