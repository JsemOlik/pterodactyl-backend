//! What someone who opens an invite link sees and does.

use laravel::auth::{Auth, Authenticated};
use laravel::axum::extract::FromRequestParts;
use laravel::axum::http::request::Parts;
use laravel::db;
use laravel::hash::Password;
use laravel::model::{create, update};
use laravel::prelude::*;
use laravel::time::Timestamp;
use laravel::validation::ValidRequest;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::activity::Activity;
use crate::http::handlers::account::AccountResource;
use crate::http::server_access::ServerAccess;
use crate::models::{Node, Server, ServerInvite, Subuser, User};
use crate::permissions::Permission;

/// The invite whose link was opened. It has to still work, and whoever made it must still be allowed to add people.
///
/// Take it before the input, so nobody without a link can find out which usernames and emails are taken.
pub struct OpenInvite {
    invite: ServerInvite,
    maker: ServerAccess,
}

#[derive(Deserialize)]
struct TokenParam {
    token: String,
}

impl<S: Send + Sync> FromRequestParts<S> for OpenInvite {
    type Rejection = laravel::Error;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> laravel::Result<Self> {
        let Params(TokenParam { token }) = Params::<TokenParam>::from_request_parts(parts, state).await?;
        let invite = ServerInvite::query()
            .filter(ServerInvite::token_hash.eq(ServerInvite::hash(&token)))
            .with(ServerInvite::user)
            .first()
            .await?
            .filter(ServerInvite::is_open)
            .ok_or_else(gone)?;
        let server = Server::query()
            .filter(Server::id.eq(invite.server_id))
            .with((Server::node, Server::egg))
            .first()
            .await?
            .ok_or_else(gone)?;
        let node = Node::clone(&server.node);
        let maker = ServerAccess::resolve(server, node, User::clone(&invite.user))
            .await?
            .filter(|maker| maker.can(Permission::UserCreate))
            .ok_or_else(gone)?;

        Ok(Self { invite, maker })
    }
}

impl OpenInvite {
    /// What the link gives: what it was made with, as far as its maker still has it.
    fn permissions(&self) -> Vec<Permission> {
        let given = self.invite.permissions.0.iter().copied();
        given
            .filter(|permission| *permission == Permission::WebsocketConnect || self.maker.can(*permission))
            .collect()
    }

    /// Uses the link up once and gives `user` access. Someone who already has access keeps what they have, and
    /// doesn't count. Call it in a transaction.
    async fn join(&self, user: &User, request: &Request) -> laravel::Result<()> {
        // Two people can't both take the last use.
        let mut invite = ServerInvite::query()
            .filter(ServerInvite::id.eq(self.invite.id))
            .lock_for_update()
            .first()
            .await?
            .ok_or_else(gone)?;
        let server = &self.maker.server;
        let joined = Subuser::query()
            .filter(Subuser::server_id.eq(server.id) & Subuser::user_id.eq(user.id))
            .exists()
            .await?;
        if joined || server.owner_id == user.id {
            return Ok(());
        }
        if !invite.is_open() {
            return Err(gone());
        }

        let permissions = self.permissions();
        create!(Subuser {
            user_id: user.id,
            server_id: server.id,
            permissions: db::Json(permissions.clone()),
        })
        .await?;
        let uses = invite.uses + 1;
        update!(invite { uses }).await?;

        Activity::event("server:invite.accept", request)
            .actor(user)
            .subject(server)
            .subject(user)
            .property("email", &user.email)
            .property("invited_by", &self.maker.user.username)
            .property("permissions", &permissions)
            .log()
            .await?;

        Ok(())
    }

    async fn joined(&self, user: &User) -> laravel::Result<JoinedServer> {
        Ok(JoinedServer {
            server: self.maker.server.short_id.clone(),
            account: AccountResource::new(user).await?,
        })
    }
}

fn gone() -> laravel::Error {
    laravel::abort_with(404, "This invite link doesn't work any more. Ask for a new one.")
}

#[derive(Serialize, ToSchema)]
pub struct InviteDetails {
    pub server_name: String,
    /// The username of whoever made the link.
    pub invited_by: String,
    pub permissions: Vec<Permission>,
    #[schema(value_type = String, format = DateTime)]
    pub expires_at: Timestamp,
}

#[derive(Serialize, ToSchema)]
pub struct JoinedServer {
    /// The server's short id.
    pub server: String,
    pub account: AccountResource,
}

/// What an invite link is for. Anyone with the link can see it.
#[utoipa::path(
    get,
    path = "/api/v1/invites/{token}", operation_id = "getInvite",
    tag = "invites",
    params(("token" = String, Path)),
    responses(
        (status = 200, body = InviteDetails),
        (status = 404, description = "The link is wrong, used up, expired or deleted"),
        (status = 429)
    )
)]
pub async fn show(invite: OpenInvite) -> Json<InviteDetails> {
    Json(InviteDetails {
        server_name: invite.maker.server.name.clone(),
        invited_by: invite.maker.user.username.clone(),
        permissions: invite.permissions(),
        expires_at: invite.invite.expires_at,
    })
}

/// Join the server with the account you're signed in to.
#[utoipa::path(
    post,
    path = "/api/v1/invites/{token}/accept", operation_id = "acceptInvite",
    tag = "invites",
    params(("token" = String, Path)),
    responses((status = 200, body = JoinedServer), (status = 401), (status = 404), (status = 429))
)]
pub async fn accept(
    Authenticated(user): Authenticated<User>,
    invite: OpenInvite,
    request: Request,
) -> laravel::Result<Json<JoinedServer>> {
    db::transaction(async |_| invite.join(&user, &request).await).await?;

    Ok(Json(invite.joined(&user).await?))
}

#[laravel::input]
#[validate(anyone)]
#[derive(ToSchema)]
pub struct InviteAccount {
    #[transform(lowercase)]
    #[validate(
        required,
        max_length(191),
        regex(r"\A[a-z0-9][a-z0-9_.-]+[a-z0-9]\z").message(
            "The :attribute must start and end with a letter or number, and contain only letters, numbers, dashes, underscores and periods."
        ),
        unique(User::username)
    )]
    username: String,
    #[transform(lowercase)]
    #[validate(required, email, max_length(191), unique(User::email))]
    email: String,
    #[validate(required, password, confirmed)]
    #[schema(value_type = String, format = Password)]
    password: Password,
    #[schema(value_type = String, format = Password)]
    #[allow(dead_code)]
    password_confirmation: Option<Password>,
}

/// Make an account with an invite link, join the server, and sign in.
#[utoipa::path(
    post,
    path = "/api/v1/invites/{token}/account", operation_id = "createInviteAccount",
    tag = "invites",
    params(("token" = String, Path)),
    request_body = InviteAccount,
    responses(
        (status = 201, body = JoinedServer),
        (status = 404),
        (status = 409, description = "You're already signed in"),
        (status = 422),
        (status = 429)
    )
)]
pub async fn store(
    invite: OpenInvite,
    auth: Auth<User>,
    input: ValidRequest<InviteAccount>,
) -> laravel::Result<(StatusCode, Json<JoinedServer>)> {
    if auth.check().await? {
        return Err(laravel::abort_with(
            409,
            "You're already signed in. Join with that account.",
        ));
    }

    // If the link was just used up, no account is left behind.
    let user = db::transaction(async |_| {
        let user = create!(User {
            uuid: laravel::str::uuid(),
            username: &input.username,
            email: &input.email,
            name: &input.username,
            password: &input.password,
            language: "en",
        })
        .await?;
        invite.join(&user, input.request()).await?;

        Ok(user)
    })
    .await?;
    auth.login(&user).await?;
    Activity::event("auth:success", input.request())
        .actor(&user)
        .subject(&user)
        .log()
        .await?;

    Ok((StatusCode::CREATED, Json(invite.joined(&user).await?)))
}
