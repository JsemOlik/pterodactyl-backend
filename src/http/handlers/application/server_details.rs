use laravel::auth::Authenticated;
use laravel::model::update;
use laravel::prelude::*;
use laravel::validation::{ValidRequest, ValidatesRequest};
use serde_json::Value;

use super::servers::render;
use super::users::ShowQuery;
use crate::activity::Activity;
use crate::http::fractal::{may_write, write_include};
use crate::http::guards::ApplicationCaller;
use crate::models::{Resource, Server, User};

#[laravel::input]
pub struct UpdateDetails {
    /// Left out or blank, the server has none.
    #[validate(max_length(191), unique(Server::external_id, ignore = route("server")))]
    external_id: Option<String>,
    #[validate(required, max_length(191))]
    name: String,
    #[validate(required, exists(User::id))]
    user: u64,
    description: Option<String>,
    include: Option<String>,
}

impl ValidatesRequest for UpdateDetails {
    async fn authorize(request: &Request) -> laravel::Result<bool> {
        may_write(request, Resource::Servers).await
    }
}

/// Change a server's name, description, external ID and owner.
pub async fn update(
    Authenticated(caller): Authenticated<ApplicationCaller>,
    mut server: Server,
    Query(query): Query<ShowQuery>,
    input: ValidRequest<UpdateDetails>,
) -> laravel::Result<Json<Value>> {
    let previous = server.clone();
    update!(server {
        external_id: input.external_id.clone().filter(|id| !id.trim().is_empty()),
        name: &input.name,
        owner_id: input.user,
        description: input.description.clone().unwrap_or_default(),
    })
    .await?;

    if previous.name != server.name {
        Activity::event("server:settings.rename", input.request())
            .actor(&caller.user)
            .subject(&server)
            .property("old", &previous.name)
            .property("new", &server.name)
            .log()
            .await?;
    }
    if previous.description != server.description {
        Activity::event("server:settings.description", input.request())
            .actor(&caller.user)
            .subject(&server)
            .property("old", &previous.description)
            .property("new", &server.description)
            .log()
            .await?;
    }

    render(
        caller,
        server,
        write_include(query.include.as_deref(), input.include.as_deref()),
    )
    .await
}
