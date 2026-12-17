use laravel::auth::Authenticated;
use laravel::prelude::*;
use laravel::str::Uuid;
use serde_json::Value;

use crate::http::fractal::{Fractal, page, per_page, single, transformers};
use crate::http::guards::ApplicationCaller;
use crate::models::{Access, Resource, User};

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
