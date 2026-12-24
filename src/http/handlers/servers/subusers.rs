//! The people besides the owner who may use a server, and what each of them may do.

use laravel::auth::Passwords;
use laravel::http::NoContent;
use laravel::model::{create, update};
use laravel::prelude::*;
use laravel::str::{self, Uuid};
use laravel::time::Timestamp;
use laravel::validation::{ValidRequest, invalid};
use serde::Serialize;
use utoipa::ToSchema;

use crate::config::frontend::frontend_url;
use crate::http::server_access::{ClientServer, ServerAccess};
use crate::jobs::RevokeServerAccess;
use crate::mail::SubuserInvitation;
use crate::models::{ServerInvite, Subuser, User};
use crate::permissions::Permission;

#[derive(Serialize, ToSchema)]
#[schema(as = Subuser)]
pub struct SubuserResource {
    /// The user's UUID, which identifies the subuser in URLs.
    #[schema(value_type = String, format = Uuid)]
    pub uuid: Uuid,
    pub username: String,
    pub email: String,
    pub two_factor_enabled: bool,
    pub permissions: Vec<Permission>,
    #[schema(value_type = String, format = DateTime)]
    pub created_at: Timestamp,
}

impl SubuserResource {
    fn new(subuser: &Subuser, user: &User) -> Self {
        Self {
            uuid: user.uuid,
            username: user.username.clone(),
            email: user.email.clone(),
            two_factor_enabled: user.has_two_factor(),
            permissions: subuser.permissions.0.clone(),
            created_at: subuser.created_at,
        }
    }
}

/// The server's subusers, oldest first.
#[utoipa::path(
    get,
    path = "/api/v1/servers/{server}/users", operation_id = "listMySubusers",
    tag = "subusers",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    responses((status = 200, body = Vec<SubuserResource>), (status = 403), (status = 404), (status = 409))
)]
pub async fn index(access: ClientServer) -> laravel::Result<Json<Vec<SubuserResource>>> {
    access.authorize(Permission::UserRead)?;

    let subusers = Subuser::query()
        .filter(Subuser::server_id.eq(access.server.id))
        .with(Subuser::user)
        .order_by(Subuser::id)
        .get()
        .await?;

    Ok(Json(
        subusers
            .iter()
            .map(|subuser| SubuserResource::new(subuser, &subuser.user))
            .collect(),
    ))
}

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct NewSubuser {
    /// Someone without an account gets one, and an email to choose a password.
    #[transform(lowercase)]
    #[validate(required, email, max_length(191))]
    email: String,
    /// `websocket.connect` is always included, since the console needs it.
    #[validate(required, max_items(100))]
    permissions: Vec<Permission>,
}

/// Add a subuser by email.
#[utoipa::path(
    post,
    path = "/api/v1/servers/{server}/users", operation_id = "createMySubuser",
    tag = "subusers",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    request_body = NewSubuser,
    responses(
        (status = 201, body = SubuserResource),
        (status = 403, description = "Missing `user.create`, or giving a permission you don't have"),
        (status = 404),
        (status = 409),
        (status = 422, description = "The email is the owner's, or already a subuser's"),
        (status = 429)
    )
)]
pub async fn store(
    access: ClientServer,
    passwords: Passwords<User>,
    input: ValidRequest<NewSubuser>,
) -> laravel::Result<(StatusCode, Json<SubuserResource>)> {
    access.authorize(Permission::UserCreate)?;
    let permissions = grantable(&access, &input.permissions, &[])?;

    let existing = User::first_where(User::email.eq(&input.email)).await?;
    if let Some(user) = &existing {
        if user.id == access.server.owner_id {
            invalid!(email => "That's the server's owner, who can already do everything.");
        }
        let taken = Subuser::query()
            .filter(Subuser::server_id.eq(access.server.id) & Subuser::user_id.eq(user.id))
            .exists()
            .await?;
        if taken {
            invalid!(email => "That person is already a subuser here.");
        }
    }
    let invited = existing.is_none();
    let user = match existing {
        Some(user) => user,
        None => create_account(&input.email).await?,
    };

    let subuser = create!(Subuser {
        user_id: user.id,
        server_id: access.server.id,
        permissions: laravel::db::Json(permissions.clone()),
    })
    .await?;
    access
        .activity("server:subuser.create", input.request())
        .subject(&user)
        .property("email", &user.email)
        .property("permissions", &permissions)
        .log()
        .await?;

    if invited {
        let server = access.server.name.clone();
        let email = user.email.clone();
        passwords
            .send_reset_link_with(&email, async |user, token| {
                let url = frontend_url(&format!("/password/reset/{token}"), &[("email", &email)])?;

                crate::mail::queue(&user, SubuserInvitation { server, url }).await
            })
            .await?;
    }

    Ok((StatusCode::CREATED, Json(SubuserResource::new(&subuser, &user))))
}

/// One subuser.
#[utoipa::path(
    get,
    path = "/api/v1/servers/{server}/users/{user}", operation_id = "getMySubuser",
    tag = "subusers",
    params(
        ("server" = String, Path, description = "The server's UUID or short id"),
        ("user" = String, Path, description = "The subuser's user UUID"),
    ),
    responses((status = 200, body = SubuserResource), (status = 403), (status = 404), (status = 409))
)]
pub async fn show(
    access: ClientServer,
    Params(params): Params<SubuserParams>,
) -> laravel::Result<Json<SubuserResource>> {
    access.authorize(Permission::UserRead)?;
    let (subuser, user) = find(&access, &params).await?;

    Ok(Json(SubuserResource::new(&subuser, &user)))
}

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct UpdateSubuser {
    /// The full new set. `websocket.connect` is always included.
    #[validate(required, max_items(100))]
    permissions: Vec<Permission>,
}

/// Change what a subuser may do. Their open console and SFTP sessions are closed, so the change applies at once.
#[utoipa::path(
    patch,
    path = "/api/v1/servers/{server}/users/{user}", operation_id = "updateMySubuser",
    tag = "subusers",
    params(
        ("server" = String, Path, description = "The server's UUID or short id"),
        ("user" = String, Path, description = "The subuser's user UUID"),
    ),
    request_body = UpdateSubuser,
    responses(
        (status = 200, body = SubuserResource),
        (status = 403, description = "Missing `user.update`, editing yourself, or giving a permission you don't have"),
        (status = 404),
        (status = 409),
        (status = 422)
    )
)]
pub async fn update(
    access: ClientServer,
    Params(params): Params<SubuserParams>,
    input: ValidRequest<UpdateSubuser>,
) -> laravel::Result<Json<SubuserResource>> {
    access.authorize(Permission::UserUpdate)?;
    let (mut subuser, user) = find(&access, &params).await?;
    let old = subuser.permissions.0.clone();
    let new = grantable(&access, &input.permissions, &old)?;

    if sorted(&old) != sorted(&new) {
        update!(subuser {
            permissions: laravel::db::Json(new.clone())
        })
        .await?;
        RevokeServerAccess {
            user: user.uuid,
            server_id: access.server.id,
        }
        .dispatch()
        .await?;
        access
            .activity("server:subuser.update", input.request())
            .subject(&user)
            .property("email", &user.email)
            .property("old", &old)
            .property("new", &new)
            .property("revoked", true)
            .log()
            .await?;
    }

    Ok(Json(SubuserResource::new(&subuser, &user)))
}

/// Remove a subuser. Their open console and SFTP sessions are closed.
#[utoipa::path(
    delete,
    path = "/api/v1/servers/{server}/users/{user}", operation_id = "deleteMySubuser",
    tag = "subusers",
    params(
        ("server" = String, Path, description = "The server's UUID or short id"),
        ("user" = String, Path, description = "The subuser's user UUID"),
    ),
    responses(
        (status = 204),
        (status = 403, description = "Missing `user.delete`, or removing yourself"),
        (status = 404),
        (status = 409)
    )
)]
pub async fn destroy(
    access: ClientServer,
    Params(params): Params<SubuserParams>,
    request: Request,
) -> laravel::Result<NoContent> {
    access.authorize(Permission::UserDelete)?;
    let (subuser, user) = find(&access, &params).await?;

    subuser.delete().await?;
    // Or they could let themselves back in.
    ServerInvite::query()
        .filter(ServerInvite::server_id.eq(access.server.id) & ServerInvite::user_id.eq(user.id))
        .delete()
        .await?;
    RevokeServerAccess {
        user: user.uuid,
        server_id: access.server.id,
    }
    .dispatch()
    .await?;
    access
        .activity("server:subuser.delete", &request)
        .subject(&user)
        .property("email", &user.email)
        .property("revoked", true)
        .log()
        .await?;

    Ok(NoContent)
}

#[derive(serde::Deserialize)]
pub struct SubuserParams {
    user: String,
}

/// The subuser the route names. Nobody may change their own access.
async fn find(access: &ServerAccess, params: &SubuserParams) -> laravel::Result<(Subuser, User)> {
    let uuid = params.user.parse::<Uuid>().map_err(|_| laravel::abort(404))?;
    let user = User::first_where(User::uuid.eq(uuid))
        .await?
        .ok_or_else(|| laravel::abort(404))?;
    let subuser = Subuser::first_where(Subuser::server_id.eq(access.server.id) & Subuser::user_id.eq(user.id))
        .await?
        .ok_or_else(|| laravel::abort(404))?;
    if user.id == access.user.id {
        return Err(laravel::abort_with(
            403,
            "You can't change your own access to this server.",
        ));
    }

    Ok((subuser, user))
}

/// The permissions to store, once checked: a subuser may only hand out what they hold themselves, plus what the
/// target already has. The console always needs `websocket.connect`.
pub(super) fn grantable(
    access: &ServerAccess,
    requested: &[Permission],
    current: &[Permission],
) -> laravel::Result<Vec<Permission>> {
    if requested.iter().any(|p| {
        p.capability()
            .is_some_and(|c| !access.server.capabilities().contains(&c))
            && !current.contains(p)
    }) {
        return Err(laravel::abort(403));
    }
    if !access.has_full_access() {
        let allowed = |permission: &Permission| access.can(*permission) || current.contains(permission);
        if !requested.iter().all(allowed) {
            return Err(laravel::abort_with(
                403,
                "You can't give a subuser a permission you don't have yourself.",
            ));
        }
    }

    let mut permissions = vec![Permission::WebsocketConnect];
    for permission in requested {
        if !permissions.contains(permission) {
            permissions.push(*permission);
        }
    }

    Ok(permissions)
}

fn sorted(permissions: &[Permission]) -> Vec<String> {
    let mut keys: Vec<String> = permissions.iter().map(|permission| permission.key()).collect();
    keys.sort();
    keys.dedup();
    keys
}

/// An account for someone added by email. Its password is random until they choose one from the invitation.
async fn create_account(email: &str) -> laravel::Result<User> {
    let local = email.split('@').next().unwrap_or(email);
    let cleaned: String = local
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
        .collect();
    let base: String = cleaned.trim_start_matches(['_', '.', '-']).chars().take(60).collect();
    let username = format!("{base}{}", str::random(4)).to_lowercase();

    create!(User {
        uuid: str::uuid(),
        username: &username,
        email,
        name: local,
        password: str::random(64),
    })
    .await
}
