pub mod two_factor;

use laravel::auth::{Authenticated, Passwords};
use laravel::hash::Password;
use laravel::http::NoContent;
use laravel::model::create;
use laravel::pagination::Paginator;
use laravel::prelude::*;
use laravel::str::{self, Uuid};
use laravel::time::Timestamp;
use laravel::validation::{ValidRequest, invalid};
use serde::Serialize;
use utoipa::ToSchema;

use crate::activity::Activity;
use crate::models::{Server, Subuser, User};
use crate::openapi::Page;

/// A user, as admins see them in lists and pickers.
#[derive(Serialize, ToSchema)]
pub struct UserSummary {
    pub id: u64,
    #[schema(value_type = String, format = Uuid)]
    pub uuid: Uuid,
    pub username: String,
    pub email: String,
    pub name: String,
    pub root_admin: bool,
    pub two_factor_enabled: bool,
    #[schema(value_type = String, format = DateTime)]
    pub created_at: Timestamp,
}

impl From<User> for UserSummary {
    fn from(user: User) -> Self {
        Self {
            two_factor_enabled: user.has_two_factor(),
            id: user.id,
            uuid: user.uuid,
            username: user.username,
            email: user.email,
            name: user.name,
            root_admin: user.root_admin,
            created_at: user.created_at,
        }
    }
}

#[laravel::query]
pub struct UserFilters {
    /// Matches the username, email, or name.
    search: Option<String>,
    #[default = 50]
    #[validate(min_value(1), max_value(100))]
    per_page: u64,
}

#[utoipa::path(
    get,
    path = "/api/v1/admin/users", operation_id = "listUsers",
    tag = "admin",
    params(
        ("search" = Option<String>, Query, description = "Matches the username, email, or name"),
        ("page" = Option<u64>, Query, description = "Page number, from 1"),
        ("per_page" = Option<u64>, Query, description = "Users per page, 1 to 100 (default 50)"),
    ),
    responses((status = 200, body = Page<UserSummary>))
)]
pub async fn index(Query(filters): Query<UserFilters>) -> laravel::Result<Json<Paginator<UserSummary>>> {
    let search = filters
        .search
        .as_deref()
        .map(str::trim)
        .filter(|search| !search.is_empty());

    let users = User::query()
        .when_some(search, |query, search| {
            query.filter(User::username.contains(search) | User::email.contains(search) | User::name.contains(search))
        })
        .order_by(User::username)
        .paginate(filters.per_page)
        .await?
        .map(UserSummary::from);

    Ok(Json(users))
}

/// A user, with what an admin needs to edit or delete them.
#[derive(Serialize, ToSchema)]
pub struct UserResource {
    #[serde(flatten)]
    pub user: UserSummary,
    /// An ID another system, like a billing panel, knows the user by.
    pub external_id: Option<String>,
    /// Servers the user owns. They have to be deleted or given to someone else before the user can be deleted.
    pub servers_count: u64,
    /// Servers the user was invited to as a subuser.
    pub subuser_count: u64,
    #[schema(value_type = String, format = DateTime)]
    pub updated_at: Timestamp,
}

async fn find(id: u64) -> laravel::Result<UserResource> {
    let user = User::find_or_fail(id).await?;
    let servers_count = Server::query().filter(Server::owner_id.eq(id)).count().await?;
    let subuser_count = Subuser::query().filter(Subuser::user_id.eq(id)).count().await?;

    Ok(UserResource {
        external_id: user.external_id.clone(),
        updated_at: user.updated_at,
        user: UserSummary::from(user),
        servers_count,
        subuser_count,
    })
}

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct StoreUser {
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
    #[validate(required, max_length(191))]
    name: String,
    /// Leave out to email the user a link to choose their own.
    #[validate(password)]
    #[schema(value_type = Option<String>, format = Password)]
    password: Option<Password>,
    #[serde(default)]
    root_admin: bool,
    #[validate(max_length(191), unique(User::external_id))]
    external_id: Option<String>,
}

/// Make an account. The user is emailed either a link to choose a password, or a note to sign in with the one set here.
#[utoipa::path(
    post,
    path = "/api/v1/admin/users", operation_id = "createUser",
    tag = "admin",
    request_body = StoreUser,
    responses((status = 201, body = UserResource), (status = 422))
)]
pub async fn store(
    Authenticated(admin): Authenticated<User>,
    passwords: Passwords<User>,
    input: ValidRequest<StoreUser>,
) -> laravel::Result<(StatusCode, Json<UserResource>)> {
    let password = input
        .password
        .clone()
        .unwrap_or_else(|| Password::from(str::random(64)));
    let external_id = input.external_id.as_deref().map(str::trim).filter(|id| !id.is_empty());
    let user = create!(User {
        uuid: str::uuid(),
        external_id,
        username: &input.username,
        email: &input.email,
        name: input.name.trim(),
        password: &password,
        root_admin: input.root_admin,
        language: "en",
    })
    .await?;

    Activity::event("admin:user.create", input.request())
        .actor(&admin)
        .subject(&user)
        .property("username", &user.username)
        .property("admin", user.root_admin)
        .log()
        .await?;
    crate::mail::welcome(&passwords, &user, input.password.is_none()).await?;

    Ok((StatusCode::CREATED, Json(find(user.id).await?)))
}

#[utoipa::path(
    get,
    path = "/api/v1/admin/users/{user}", operation_id = "getUser",
    tag = "admin",
    params(("user" = u64, Path)),
    responses((status = 200, body = UserResource), (status = 404))
)]
pub async fn show(user: User) -> laravel::Result<Json<UserResource>> {
    Ok(Json(find(user.id).await?))
}

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct UpdateUser {
    #[transform(lowercase)]
    #[validate(
        required,
        max_length(191),
        regex(r"\A[a-z0-9][a-z0-9_.-]+[a-z0-9]\z").message(
            "The :attribute must start and end with a letter or number, and contain only letters, numbers, dashes, underscores and periods."
        ),
        unique(User::username, ignore = route("user"))
    )]
    username: String,
    #[transform(lowercase)]
    #[validate(required, email, max_length(191), unique(User::email, ignore = route("user")))]
    email: String,
    #[validate(required, max_length(191))]
    name: String,
    /// A new password, which signs the user out everywhere. Leave out to keep theirs.
    #[validate(password)]
    #[schema(value_type = Option<String>, format = Password)]
    password: Option<Password>,
    root_admin: bool,
    #[validate(max_length(191), unique(User::external_id, ignore = route("user")))]
    external_id: Option<String>,
}

/// Change a user's details. Admins can't take away their own admin access or set their own password here.
#[utoipa::path(
    put,
    path = "/api/v1/admin/users/{user}", operation_id = "updateUser",
    tag = "admin",
    params(("user" = u64, Path)),
    request_body = UpdateUser,
    responses((status = 200, body = UserResource), (status = 404), (status = 422))
)]
pub async fn update(
    Authenticated(admin): Authenticated<User>,
    mut user: User,
    input: ValidRequest<UpdateUser>,
) -> laravel::Result<Json<UserResource>> {
    let yourself = user.id == admin.id;
    let admin_changed = input.root_admin != user.root_admin;
    if yourself && !input.root_admin {
        invalid!(root_admin => "You can't take away your own admin access.");
    }
    if yourself && input.password.is_some() {
        invalid!(password => "Change your own password from your account settings.");
    }

    let external_id = input.external_id.as_deref().map(str::trim).filter(|id| !id.is_empty());
    let mut changes = user
        .update()
        .username(&input.username)
        .email(&input.email)
        .name(input.name.trim())
        .root_admin(input.root_admin)
        .external_id(external_id);
    if let Some(password) = &input.password {
        changes = changes.password(password);
    }
    changes.await?;

    let mut activity = Activity::event("admin:user.update", input.request())
        .actor(&admin)
        .subject(&user);
    if admin_changed {
        activity = activity.property("admin", input.root_admin);
    }
    if input.password.is_some() {
        activity = activity.property("password_changed", true);
    }
    activity.log().await?;

    Ok(Json(find(user.id).await?))
}

/// Delete a user, with their keys and subuser access. Refused while they own servers, and for yourself.
#[utoipa::path(
    delete,
    path = "/api/v1/admin/users/{user}", operation_id = "deleteUser",
    tag = "admin",
    params(("user" = u64, Path)),
    responses(
        (status = 204),
        (status = 404),
        (status = 409, description = "The user owns servers, or is the admin making the request"),
    )
)]
pub async fn destroy(
    Authenticated(admin): Authenticated<User>,
    user: User,
    request: Request,
) -> laravel::Result<NoContent> {
    if user.id == admin.id {
        return Err(laravel::abort_with(409, "You can't delete your own account."));
    }
    let servers = Server::query().filter(Server::owner_id.eq(user.id)).count().await?;
    if servers > 0 {
        return Err(laravel::abort_with(
            409,
            format!(
                "{} owns {servers} server(s). Delete them or give them to someone else first.",
                user.username
            ),
        ));
    }
    User::query().filter(User::id.eq(user.id)).delete().await?;

    Activity::event("admin:user.delete", &request)
        .actor(&admin)
        .property("username", &user.username)
        .property("email", &user.email)
        .log()
        .await?;

    Ok(NoContent)
}
