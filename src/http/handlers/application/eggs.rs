use laravel::auth::Authenticated;
use laravel::prelude::*;
use serde_json::Value;

use super::users::ShowQuery;
use crate::http::fractal::{Fractal, page, per_page, transformers};
use crate::http::guards::ApplicationCaller;
use crate::models::{Access, Egg, Resource, Tag};

#[laravel::input]
#[derive(Default)]
pub struct EggFilter {
    name: Option<String>,
    /// A tag's slug.
    tag: Option<String>,
}

#[laravel::query]
pub struct EggQuery {
    include: Option<String>,
    filter: Option<EggFilter>,
    #[validate(one_of("id", "-id", "name", "-name"))]
    sort: Option<String>,
    per_page: Option<String>,
}

pub async fn index(
    Authenticated(caller): Authenticated<ApplicationCaller>,
    Query(query): Query<EggQuery>,
) -> laravel::Result<Json<Value>> {
    caller.authorize(Resource::Eggs, Access::Read)?;
    let filter = query.filter.unwrap_or_default();

    let eggs = Egg::query()
        .when_some(filter.name.as_deref(), |query, name| {
            query.filter(Egg::name.contains(name))
        })
        .when_some(filter.tag.as_deref(), |query, slug| {
            query.has_where(Egg::tags, Tag::slug.eq(slug.trim()))
        })
        .order_by(match query.sort.as_deref() {
            Some("-id") => Egg::id.desc(),
            Some("name") => Egg::name.asc(),
            Some("-name") => Egg::name.desc(),
            _ => Egg::id.asc(),
        })
        .order_by(Egg::id)
        .paginate(per_page(query.per_page.as_deref())?)
        .await?;

    let fractal = Fractal::new(caller, query.include.as_deref());
    let items = transformers::eggs(&fractal, "", eggs.items().to_vec()).await?;
    Ok(Json(page(&eggs, items)))
}

pub async fn show(
    Authenticated(caller): Authenticated<ApplicationCaller>,
    egg: Egg,
    Query(query): Query<ShowQuery>,
) -> laravel::Result<Json<Value>> {
    caller.authorize(Resource::Eggs, Access::Read)?;
    let fractal = Fractal::new(caller, query.include.as_deref());
    let mut rendered = transformers::eggs(&fractal, "", vec![egg]).await?;
    Ok(Json(rendered.remove(0)))
}
