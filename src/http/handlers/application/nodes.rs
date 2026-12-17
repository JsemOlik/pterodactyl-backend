use laravel::auth::Authenticated;
use laravel::http::NoContent;
use laravel::model::{create, update};
use laravel::prelude::*;
use laravel::str::{self, Uuid};
use laravel::validation::{Sometimes, ValidatesRequest};
use serde_json::Value;

use super::users::ShowQuery;
use crate::http::fractal::errors::api_error;
use crate::http::fractal::{
    Fractal, created, extended, may_write, page, per_page, single, transformers, write_include,
};
use crate::http::guards::ApplicationCaller;
use crate::models::{Access, Location, Node, Resource, Scheme, Server, checked_fqdn, daemon_token};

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

/// A node's settings as the old panel took them. Fields marked `Sometimes` may be left out: a new node gets the
/// default, and a changed one keeps what it had.
#[laravel::input(fills = Node)]
pub struct NodeInput {
    #[validate(required, regex(r"\A[\w .-]{1,100}\z"))]
    name: String,
    #[validate(max_length(2000))]
    description: Sometimes<Option<String>>,
    #[validate(required, exists(Location::id))]
    location_id: u64,
    public: Sometimes<bool>,
    #[validate(required, max_length(191))]
    fqdn: String,
    #[validate(required)]
    scheme: Scheme,
    behind_proxy: Sometimes<bool>,
    maintenance_mode: Sometimes<bool>,
    #[validate(required, min_value(1))]
    memory: u64,
    #[validate(required, min_value(-1))]
    memory_overallocate: i32,
    #[validate(required, min_value(1))]
    disk: u64,
    #[validate(required, min_value(-1))]
    disk_overallocate: i32,
    #[validate(min_value(1), max_value(1_048_576))]
    upload_size: Sometimes<i32>,
    #[validate(required, min_value(1), max_value(65535))]
    daemon_listen: i32,
    #[validate(required, min_value(1), max_value(65535))]
    daemon_sftp: i32,
    #[validate(required, max_length(191), regex(r"\A/[\w.\-/]+\z"))]
    daemon_base: Sometimes<String>,
    /// Give the node a new token for Wings. Only read when changing a node.
    #[fill(skip)]
    reset_secret: Option<bool>,
    #[fill(skip)]
    include: Option<String>,
}

impl ValidatesRequest for NodeInput {
    async fn authorize(request: &Request) -> laravel::Result<bool> {
        may_write(request, Resource::Nodes).await
    }
}

impl NodeInput {
    fn check_fqdn(&mut self) -> laravel::Result<()> {
        let behind_proxy = self.behind_proxy.present().copied().unwrap_or(false);
        self.fqdn = checked_fqdn(&self.fqdn, self.scheme, behind_proxy)?;
        Ok(())
    }
}

pub async fn store(
    Authenticated(caller): Authenticated<ApplicationCaller>,
    Query(query): Query<ShowQuery>,
    Valid(mut input): Valid<NodeInput>,
) -> laravel::Result<(StatusCode, Json<Value>)> {
    input.check_fqdn()?;
    let (token_id, token) = daemon_token();
    let node = create!(Node {
        uuid: str::uuid(),
        daemon_token_id: token_id,
        daemon_token: token,
        ..&input
    })
    .await?;

    let include = write_include(query.include.as_deref(), input.include.as_deref());
    let fractal = Fractal::new(caller, include);
    let mut rendered = transformers::nodes(&fractal, "", vec![node.clone()]).await?;
    Ok(created(extended(rendered.remove(0)), &format!("nodes/{}", node.id)))
}

/// Change a node and send Wings its new configuration. When Wings can't be reached, the change is still saved,
/// but the response is the old panel's error saying so.
pub async fn update(
    Authenticated(caller): Authenticated<ApplicationCaller>,
    mut node: Node,
    Query(query): Query<ShowQuery>,
    Valid(mut input): Valid<NodeInput>,
) -> laravel::Result<Json<Value>> {
    input.check_fqdn()?;
    let previous = node.clone();
    update!(node { ..&input }).await?;
    if input.reset_secret == Some(true) {
        let (token_id, token) = daemon_token();
        update!(node {
            daemon_token_id: token_id,
            daemon_token: token,
        })
        .await?;
    }

    if !node.push_configuration(&previous).await? {
        return Err(api_error(
            "ConfigurationNotPersistedException",
            StatusCode::BAD_REQUEST,
            "The daemon configuration has been updated, however there was an error encountered while attempting to automatically update the configuration file on the Daemon. You will need to manually update the configuration file (config.yml) for the daemon to apply these changes.",
        ));
    }

    let include = write_include(query.include.as_deref(), input.include.as_deref());
    let fractal = Fractal::new(caller, include);
    let mut rendered = transformers::nodes(&fractal, "", vec![node]).await?;
    Ok(single(rendered.remove(0)))
}

pub async fn destroy(
    Authenticated(caller): Authenticated<ApplicationCaller>,
    node: Node,
) -> laravel::Result<NoContent> {
    caller.authorize(Resource::Nodes, Access::Write)?;
    if Server::query().filter(Server::node_id.eq(node.id)).exists().await? {
        return Err(api_error(
            "HasActiveServersException",
            StatusCode::BAD_REQUEST,
            "A node must have no servers linked to it in order to be deleted.",
        ));
    }
    Node::query().filter(Node::id.eq(node.id)).delete().await?;

    Ok(NoContent)
}
