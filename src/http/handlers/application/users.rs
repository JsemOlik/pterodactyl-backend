use laravel::auth::{Authenticated, Passwords};
use laravel::hash::Password;
use laravel::http::NoContent;
use laravel::model::create;
use laravel::prelude::*;
use laravel::str::{self, Uuid};
use laravel::validation::{Sometimes, ValidRequest, ValidatesRequest};
use serde_json::Value;

use crate::activity::Activity;
use crate::config::frontend::frontend_url;
use crate::http::fractal::transformers::split_name;
use crate::http::fractal::{
    Fractal, created, extended, may_write, page, per_page, single, transformers, write_include,
};
use crate::http::guards::ApplicationCaller;
use crate::mail::AccountCreated;
use crate::models::{Access, Resource, Server, User};

#[laravel::input]
#[derive(Default)]
pub struct UserFilter {
    email: Option<String>,
    uuid: Option<String>,
    username: Option<String>,
    external_id: Option<String>,
}

#[laravel::query]
pub struct UserQuery {
    include: Option<String>,
    filter: Option<UserFilter>,
    #[validate(one_of("id", "-id", "uuid", "-uuid"))]
    sort: Option<String>,
    per_page: Option<String>,
}

pub async fn index(
    Authenticated(caller): Authenticated<ApplicationCaller>,
    Query(query): Query<UserQuery>,
) -> laravel::Result<Json<Value>> {
    caller.authorize(Resource::Users, Access::Read)?;
    let filter = query.filter.unwrap_or_default();

    let users = User::query()
        .when_some(filter.email.as_deref(), |query, email| {
            query.filter(User::email.contains(email))
        })
        .when_some(filter.uuid.as_deref(), |query, uuid| {
            match uuid.trim().parse::<Uuid>() {
                Ok(uuid) => query.filter(User::uuid.eq(uuid)),
                Err(_) => query.filter(User::id.eq(0)),
            }
        })
        .when_some(filter.username.as_deref(), |query, username| {
            query.filter(User::username.contains(username))
        })
        .when_some(filter.external_id.as_deref(), |query, external_id| {
            query.filter(User::external_id.contains(external_id))
        })
        .order_by(match query.sort.as_deref() {
            Some("-id") => User::id.desc(),
            Some("uuid") => User::uuid.asc(),
            Some("-uuid") => User::uuid.desc(),
            _ => User::id.asc(),
        })
        .paginate(per_page(query.per_page.as_deref())?)
        .await?;

    let fractal = Fractal::new(caller, query.include.as_deref());
    let items = transformers::users(&fractal, "", users.items().to_vec()).await?;
    Ok(Json(page(&users, items)))
}

#[laravel::query]
pub struct ShowQuery {
    pub include: Option<String>,
}

pub async fn show(
    Authenticated(caller): Authenticated<ApplicationCaller>,
    user: User,
    Query(query): Query<ShowQuery>,
) -> laravel::Result<Json<Value>> {
    caller.authorize(Resource::Users, Access::Read)?;
    render(caller, user, query.include.as_deref()).await
}

pub async fn render(caller: ApplicationCaller, user: User, include: Option<&str>) -> laravel::Result<Json<Value>> {
    let fractal = Fractal::new(caller, include);
    let mut rendered = transformers::users(&fractal, "", vec![user]).await?;
    Ok(single(rendered.remove(0)))
}

/// The same, without the `extensions` a view adds, as the old panel's lookups by external ID returned it.
pub async fn render_external(
    caller: ApplicationCaller,
    user: User,
    include: Option<&str>,
) -> laravel::Result<Json<Value>> {
    let fractal = Fractal::new(caller, include);
    let mut rendered = transformers::users(&fractal, "", vec![user]).await?;
    Ok(Json(rendered.remove(0)))
}

#[laravel::input]
pub struct StoreUser {
    #[validate(max_length(191), unique(User::external_id))]
    external_id: Option<String>,
    #[transform(lowercase)]
    #[validate(
        required,
        email,
        max_length(191),
        doesnt_start_with("-").message("The :attribute must not start with a dash."),
        unique(User::email)
    )]
    email: String,
    #[transform(lowercase)]
    #[validate(
        required,
        max_length(191),
        regex(r"\A[a-z0-9][a-z0-9_.-]+[a-z0-9]\z").message(
            "The :attribute must start and end with alpha-numeric characters and contain only letters, numbers, dashes, underscores, and periods."
        ),
        unique(User::username)
    )]
    username: String,
    #[validate(required, max_length(191))]
    first_name: String,
    #[validate(required, max_length(191))]
    last_name: String,
    #[validate(password)]
    password: Option<Password>,
    root_admin: Option<bool>,
    #[validate(one_of("en"))]
    language: Option<String>,
    include: Option<String>,
}

impl ValidatesRequest for StoreUser {
    async fn authorize(request: &Request) -> laravel::Result<bool> {
        may_write(request, Resource::Users).await
    }
}

/// Make an account. Without a password, the user is emailed a link to choose one.
pub async fn store(
    Authenticated(caller): Authenticated<ApplicationCaller>,
    passwords: Passwords<User>,
    Query(query): Query<ShowQuery>,
    input: ValidRequest<StoreUser>,
) -> laravel::Result<(StatusCode, Json<Value>)> {
    let admin = input.root_admin.unwrap_or(false);
    if admin && !caller.can_manage_administrators() {
        return Err(laravel::abort_with(403, "This action is unauthorized."));
    }

    let password = input
        .password
        .clone()
        .unwrap_or_else(|| Password::from(str::random(64)));
    let user = create!(User {
        uuid: str::uuid(),
        external_id: input.external_id.as_deref(),
        username: &input.username,
        email: &input.email,
        name: full_name(&input.first_name, &input.last_name),
        password: &password,
        root_admin: admin,
        language: input.language.as_deref().unwrap_or("en"),
    })
    .await?;

    Activity::event("user:user.create", input.request())
        .actor(&caller.user)
        .subject(&user)
        .property("email", &user.email)
        .property("username", &user.username)
        .property("admin", user.root_admin)
        .log()
        .await?;
    welcome(&passwords, &user, input.password.is_none()).await?;

    let include = write_include(query.include.as_deref(), input.include.as_deref());
    let fractal = Fractal::new(caller, include);
    let mut rendered = transformers::users(&fractal, "", vec![user.clone()]).await?;
    Ok(created(extended(rendered.remove(0)), &format!("users/{}", user.id)))
}

async fn welcome(passwords: &Passwords<User>, user: &User, choose_password: bool) -> laravel::Result<()> {
    let username = user.username.clone();
    if !choose_password {
        let url = frontend_url("/auth/login", &[])?;
        return crate::mail::queue(
            user,
            AccountCreated {
                username,
                url,
                choose_password,
            },
        )
        .await;
    }

    let email = user.email.clone();
    passwords
        .send_reset_link_with(&email, async |user, token| {
            let url = frontend_url(&format!("/password/reset/{token}"), &[("email", &email)])?;

            crate::mail::queue(
                &user,
                AccountCreated {
                    username,
                    url,
                    choose_password,
                },
            )
            .await
        })
        .await?;

    Ok(())
}

#[laravel::input]
pub struct UpdateUser {
    #[validate(max_length(191), unique(User::external_id, ignore = route("user")))]
    external_id: Sometimes<Option<String>>,
    #[transform(lowercase)]
    #[validate(
        required,
        email,
        max_length(191),
        doesnt_start_with("-").message("The :attribute must not start with a dash."),
        unique(User::email, ignore = route("user"))
    )]
    email: Sometimes<String>,
    #[transform(lowercase)]
    #[validate(
        required,
        max_length(191),
        regex(r"\A[a-z0-9][a-z0-9_.-]+[a-z0-9]\z").message(
            "The :attribute must start and end with alpha-numeric characters and contain only letters, numbers, dashes, underscores, and periods."
        ),
        unique(User::username, ignore = route("user"))
    )]
    username: Sometimes<String>,
    #[validate(required, max_length(191))]
    first_name: Sometimes<String>,
    #[validate(required, max_length(191))]
    last_name: Sometimes<String>,
    #[validate(password)]
    password: Sometimes<Option<Password>>,
    root_admin: Sometimes<bool>,
    #[validate(one_of("en"))]
    language: Sometimes<String>,
    include: Option<String>,
}

impl ValidatesRequest for UpdateUser {
    async fn authorize(request: &Request) -> laravel::Result<bool> {
        may_write(request, Resource::Users).await
    }
}

/// Change the fields sent. A blank password changes nothing; a blank external ID clears it. A new password signs
/// the user out everywhere.
pub async fn update(
    Authenticated(caller): Authenticated<ApplicationCaller>,
    mut user: User,
    Query(query): Query<ShowQuery>,
    Valid(input): Valid<UpdateUser>,
) -> laravel::Result<Json<Value>> {
    let promotes = input.root_admin.present() == Some(&true);
    if (user.root_admin || promotes) && !caller.can_manage_administrators() {
        return Err(laravel::abort_with(403, "This action is unauthorized."));
    }

    let name = (!input.first_name.is_missing() || !input.last_name.is_missing()).then(|| {
        let (first, last) = split_name(&user.name);
        let first = input.first_name.present().map_or(first, String::as_str);
        let last = input.last_name.present().map_or(last, String::as_str);
        full_name(first, last)
    });

    let mut changes = user.update();
    if let Some(external_id) = input.external_id.present() {
        changes = changes.external_id(external_id.as_deref());
    }
    if let Some(email) = input.email.present() {
        changes = changes.email(email);
    }
    if let Some(username) = input.username.present() {
        changes = changes.username(username);
    }
    if let Some(name) = name {
        changes = changes.name(name);
    }
    if let Some(Some(password)) = input.password.present() {
        changes = changes.password(password);
    }
    if let Some(admin) = input.root_admin.present() {
        changes = changes.root_admin(*admin);
    }
    if let Some(language) = input.language.present() {
        changes = changes.language(language);
    }
    changes.await?;

    let user = User::find_or_fail(user.id).await?;
    render(
        caller,
        user,
        write_include(query.include.as_deref(), input.include.as_deref()),
    )
    .await
}

pub async fn destroy(
    Authenticated(caller): Authenticated<ApplicationCaller>,
    user: User,
) -> laravel::Result<NoContent> {
    caller.authorize(Resource::Users, Access::Write)?;
    if user.root_admin && !caller.can_manage_administrators() {
        return Err(laravel::abort_with(403, "This action is unauthorized."));
    }
    if Server::query().filter(Server::owner_id.eq(user.id)).exists().await? {
        return Err(laravel::abort_with(
            400,
            "Cannot delete a user with active servers attached to their account. Please delete their servers before continuing.",
        ));
    }
    User::query().filter(User::id.eq(user.id)).delete().await?;

    Ok(NoContent)
}

fn full_name(first: &str, last: &str) -> String {
    format!("{} {}", first.trim(), last.trim()).trim().to_owned()
}
