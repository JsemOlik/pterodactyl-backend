use laravel::auth::Authenticated;
use laravel::prelude::*;
use laravel::str::Uuid;
use serde_json::Value;

use super::users::ShowQuery;
use crate::http::fractal::{Fractal, page, per_page, single, transformers};
use crate::http::guards::ApplicationCaller;
use crate::models::{Access, Node, Resource};

#[laravel::input]
#[derive(Default)]
pub struct NodeFilter {
    uuid: Option<String>,
    name: Option<String>,
    fqdn: Option<String>,
    daemon_token_id: Option<String>,
}

#[laravel::query]
pub struct NodeQuery {
    include: Option<String>,
    filter: Option<NodeFilter>,
    #[validate(one_of("id", "-id", "uuid", "-uuid", "memory", "-memory", "disk", "-disk"))]
    sort: Option<String>,
    per_page: Option<String>,
}

pub async fn index(
    Authenticated(caller): Authenticated<ApplicationCaller>,
    Query(query): Query<NodeQuery>,
) -> laravel::Result<Json<Value>> {
    caller.authorize(Resource::Nodes, Access::Read)?;
    let filter = query.filter.unwrap_or_default();

    let nodes = Node::query()
        .when_some(filter.uuid.as_deref(), |query, uuid| {
            match uuid.trim().parse::<Uuid>() {
                Ok(uuid) => query.filter(Node::uuid.eq(uuid)),
                Err(_) => query.filter(Node::id.eq(0)),
            }
        })
        .when_some(filter.name.as_deref(), |query, name| {
            query.filter(Node::name.contains(name))
        })
        .when_some(filter.fqdn.as_deref(), |query, fqdn| {
            query.filter(Node::fqdn.contains(fqdn))
        })
        .when_some(filter.daemon_token_id.as_deref(), |query, token_id| {
            query.filter(Node::daemon_token_id.eq(token_id))
        })
        .order_by(match query.sort.as_deref() {
            Some("-id") => Node::id.desc(),
            Some("uuid") => Node::uuid.asc(),
            Some("-uuid") => Node::uuid.desc(),
            Some("memory") => Node::memory.asc(),
            Some("-memory") => Node::memory.desc(),
            Some("disk") => Node::disk.asc(),
            Some("-disk") => Node::disk.desc(),
            _ => Node::id.asc(),
        })
        .order_by(Node::id)
        .paginate(per_page(query.per_page.as_deref())?)
        .await?;

    let fractal = Fractal::new(caller, query.include.as_deref());
    let items = transformers::nodes(&fractal, "", nodes.items().to_vec()).await?;
    Ok(Json(page(&nodes, items)))
}

pub async fn show(
    Authenticated(caller): Authenticated<ApplicationCaller>,
    node: Node,
    Query(query): Query<ShowQuery>,
) -> laravel::Result<Json<Value>> {
    caller.authorize(Resource::Nodes, Access::Read)?;
    let fractal = Fractal::new(caller, query.include.as_deref());
    let mut rendered = transformers::nodes(&fractal, "", vec![node]).await?;
    Ok(single(rendered.remove(0)))
}
