use laravel::auth::Authenticated;
use laravel::prelude::*;
use serde_json::Value;

use super::users::ShowQuery;
use crate::http::fractal::{Fractal, page, per_page, transformers};
use crate::http::guards::ApplicationCaller;
use crate::models::{Access, Resource, Tag};

#[laravel::input]
#[derive(Default)]
pub struct TagFilter {
    name: Option<String>,
    slug: Option<String>,
    /// The 1.x nest a tag was made from, which older tools look tags up by.
    legacy_nest_id: Option<String>,
}

#[laravel::query]
pub struct TagQuery {
    include: Option<String>,
    filter: Option<TagFilter>,
    #[validate(one_of("id", "-id", "name", "-name", "slug", "-slug"))]
    sort: Option<String>,
    per_page: Option<String>,
}

pub async fn index(
    Authenticated(caller): Authenticated<ApplicationCaller>,
    Query(query): Query<TagQuery>,
) -> laravel::Result<Json<Value>> {
    caller.authorize(Resource::Eggs, Access::Read)?;
    let filter = query.filter.unwrap_or_default();

    let tags = Tag::query()
        .when_some(filter.name.as_deref(), |query, name| {
            query.filter(Tag::name.contains(name))
        })
        .when_some(filter.slug.as_deref(), |query, slug| {
            query.filter(Tag::slug.contains(slug))
        })
        .when_some(filter.legacy_nest_id.as_deref(), |query, nest| {
            match nest.trim().parse::<u64>() {
                Ok(nest) => query.filter(Tag::legacy_nest_id.eq(nest)),
                Err(_) => query.filter(Tag::id.eq(0)),
            }
        })
        .order_by(match query.sort.as_deref() {
            Some("-id") => Tag::id.desc(),
            Some("name") => Tag::name.asc(),
            Some("-name") => Tag::name.desc(),
            Some("slug") => Tag::slug.asc(),
            Some("-slug") => Tag::slug.desc(),
            _ => Tag::id.asc(),
        })
        .order_by(Tag::id)
        .paginate(per_page(query.per_page.as_deref())?)
        .await?;

    let fractal = Fractal::new(caller, query.include.as_deref());
    let items = transformers::tags(&fractal, "", tags.items().to_vec()).await?;
    Ok(Json(page(&tags, items)))
}

pub async fn show(
    Authenticated(caller): Authenticated<ApplicationCaller>,
    tag: Tag,
    Query(query): Query<ShowQuery>,
) -> laravel::Result<Json<Value>> {
    caller.authorize(Resource::Eggs, Access::Read)?;
    let fractal = Fractal::new(caller, query.include.as_deref());
    let mut rendered = transformers::tags(&fractal, "", vec![tag]).await?;
    Ok(Json(rendered.remove(0)))
}
