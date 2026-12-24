//! Links that give whoever opens them access to the server.

use laravel::http::NoContent;
use laravel::model::create;
use laravel::prelude::*;
use laravel::time::Timestamp;
use laravel::validation::{ValidRequest, invalid};
use serde::Serialize;
use utoipa::ToSchema;

use super::subusers::grantable;
use crate::config::frontend::frontend_url;
use crate::http::server_access::ClientServer;
use crate::models::ServerInvite;
use crate::permissions::Permission;

const TOKEN_LENGTH: usize = 40;
/// How many links a server can have open at once.
const MAX_OPEN: u64 = 50;

#[derive(Serialize, ToSchema)]
#[schema(as = ServerInvite)]
pub struct InviteResource {
    pub id: u64,
    /// The username of whoever made it.
    pub created_by: String,
    pub permissions: Vec<Permission>,
    /// How many people have joined with it.
    pub uses: i32,
    pub max_uses: i32,
    #[schema(value_type = String, format = DateTime)]
    pub expires_at: Timestamp,
    #[schema(value_type = String, format = DateTime)]
    pub created_at: Timestamp,
}

impl InviteResource {
    fn new(invite: &ServerInvite, created_by: &str) -> Self {
        Self {
            id: invite.id,
            created_by: created_by.to_owned(),
            permissions: invite.permissions.0.clone(),
            uses: invite.uses,
            max_uses: invite.max_uses,
            expires_at: invite.expires_at,
            created_at: invite.created_at,
        }
    }
}

/// A new link. This is the only time its address is shown.
#[derive(Serialize, ToSchema)]
pub struct NewInviteLink {
    pub url: String,
    pub invite: InviteResource,
}

/// The server's invite links that still work, newest first.
#[utoipa::path(
    get,
    path = "/api/v1/servers/{server}/invites", operation_id = "listMyServerInvites",
    tag = "subusers",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    responses((status = 200, body = Vec<InviteResource>), (status = 403), (status = 404), (status = 409))
)]
pub async fn index(access: ClientServer) -> laravel::Result<Json<Vec<InviteResource>>> {
    access.authorize(Permission::UserCreate)?;

    let invites = ServerInvite::query()
        .filter(ServerInvite::server_id.eq(access.server.id))
        .with(ServerInvite::user)
        .order_by(ServerInvite::id.desc())
        .get()
        .await?;

    Ok(Json(
        invites
            .iter()
            .filter(|invite| invite.is_open())
            .map(|invite| InviteResource::new(invite, &invite.user.username))
            .collect(),
    ))
}

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct StoreInvite {
    /// `websocket.connect` is always included, since the console needs it.
    #[validate(required, max_items(100))]
    permissions: Vec<Permission>,
    /// How many people can join with it.
    #[validate(required, between(1, 1000).message("Choose between 1 and 1,000 people."))]
    max_uses: i32,
    /// How long it works for, up to a year.
    #[validate(required, between(1, 525_600).message("Choose between 1 minute and 1 year."))]
    expires_in_minutes: i32,
}

/// Make an invite link. It gives these permissions as far as its maker still has them when someone joins.
#[utoipa::path(
    post,
    path = "/api/v1/servers/{server}/invites", operation_id = "createMyServerInvite",
    tag = "subusers",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    request_body = StoreInvite,
    responses(
        (status = 201, body = NewInviteLink),
        (status = 403, description = "Missing `user.create`, or giving a permission you don't have"),
        (status = 404),
        (status = 409),
        (status = 422),
        (status = 429)
    )
)]
pub async fn store(
    access: ClientServer,
    input: ValidRequest<StoreInvite>,
) -> laravel::Result<(StatusCode, Json<NewInviteLink>)> {
    access.authorize(Permission::UserCreate)?;
    let permissions = grantable(&access, &input.permissions, &[])?;
    let now = laravel::now().timestamp();
    let open = ServerInvite::query()
        .filter(ServerInvite::server_id.eq(access.server.id) & ServerInvite::expires_at.gt(now))
        .count()
        .await?;
    if open >= MAX_OPEN {
        invalid!(max_uses => "This server has too many invite links. Delete one first.");
    }

    let token = laravel::str::random(TOKEN_LENGTH);
    let invite = create!(ServerInvite {
        server_id: access.server.id,
        user_id: access.user.id,
        token_hash: ServerInvite::hash(&token),
        permissions: laravel::db::Json(permissions.clone()),
        max_uses: input.max_uses,
        expires_at: now + i64::from(input.expires_in_minutes).minutes(),
    })
    .await?;
    access
        .activity("server:invite.create", input.request())
        .property("permissions", &permissions)
        .property("count", input.max_uses)
        .log()
        .await?;

    Ok((
        StatusCode::CREATED,
        Json(NewInviteLink {
            url: frontend_url(&format!("/invite/{token}"), &[])?,
            invite: InviteResource::new(&invite, &access.user.username),
        }),
    ))
}

#[derive(serde::Deserialize)]
pub struct InviteParams {
    invite: u64,
}

/// Delete an invite link, so it stops working. People who joined with it keep their access.
#[utoipa::path(
    delete,
    path = "/api/v1/servers/{server}/invites/{invite}", operation_id = "deleteMyServerInvite",
    tag = "subusers",
    params(
        ("server" = String, Path, description = "The server's UUID or short id"),
        ("invite" = u64, Path),
    ),
    responses((status = 204), (status = 403), (status = 404), (status = 409))
)]
pub async fn destroy(
    access: ClientServer,
    Params(params): Params<InviteParams>,
    request: Request,
) -> laravel::Result<NoContent> {
    access.authorize(Permission::UserCreate)?;
    let invite =
        ServerInvite::first_where(ServerInvite::id.eq(params.invite) & ServerInvite::server_id.eq(access.server.id))
            .await?
            .ok_or_else(|| laravel::abort(404))?;

    invite.delete().await?;
    access.activity("server:invite.delete", &request).log().await?;

    Ok(NoContent)
}
