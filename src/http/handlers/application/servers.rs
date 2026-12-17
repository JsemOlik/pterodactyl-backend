use std::collections::HashMap;

use laravel::auth::Authenticated;
use laravel::http::NoContent;
use laravel::prelude::*;
use laravel::str::Uuid;
use laravel::validation::{InvalidInput, ValidatesRequest, invalid};
use serde_json::{Map, Value};

use super::deployable_nodes::deploy_tags;
use super::users::ShowQuery;
use crate::http::fractal::errors::api_error;
use crate::http::fractal::{Fractal, may_write, page, per_page, single, transformers, write_include};
use crate::http::guards::ApplicationCaller;
use crate::models::{Access, Allocation, Egg, Resource, Server, User};
use crate::servers::{self, Deployment, NewServer, Undeployable};
use crate::variable_rules::resolve_environment;

#[laravel::input]
#[derive(Default)]
pub struct ServerFilter {
    uuid: Option<String>,
    #[serde(rename = "uuidShort")]
    uuid_short: Option<String>,
    name: Option<String>,
    description: Option<String>,
    image: Option<String>,
    external_id: Option<String>,
}

#[laravel::query]
pub struct ServerQuery {
    include: Option<String>,
    /// Matches the UUID, short ID, name, description or external ID.
    search: Option<String>,
    filter: Option<ServerFilter>,
    #[validate(one_of("id", "-id", "uuid", "-uuid"))]
    sort: Option<String>,
    per_page: Option<String>,
}

pub async fn index(
    Authenticated(caller): Authenticated<ApplicationCaller>,
    Query(query): Query<ServerQuery>,
) -> laravel::Result<Json<Value>> {
    caller.authorize(Resource::Servers, Access::Read)?;
    let filter = query.filter.unwrap_or_default();
    let search = query
        .search
        .as_deref()
        .map(str::trim)
        .filter(|search| !search.is_empty());

    let servers = Server::query()
        .when_some(search, |query, search| {
            let by_uuid = search
                .parse::<Uuid>()
                .map_or_else(|_| Server::id.eq(0), |uuid| Server::uuid.eq(uuid));
            query.filter(
                by_uuid
                    | Server::short_id.contains(search)
                    | Server::name.contains(search)
                    | Server::description.contains(search)
                    | Server::external_id.contains(search),
            )
        })
        .when_some(filter.uuid.as_deref(), |query, uuid| {
            match uuid.trim().parse::<Uuid>() {
                Ok(uuid) => query.filter(Server::uuid.eq(uuid)),
                Err(_) => query.filter(Server::id.eq(0)),
            }
        })
        .when_some(filter.uuid_short.as_deref(), |query, short| {
            query.filter(Server::short_id.contains(short))
        })
        .when_some(filter.name.as_deref(), |query, name| {
            query.filter(Server::name.contains(name))
        })
        .when_some(filter.description.as_deref(), |query, description| {
            query.filter(Server::description.contains(description))
        })
        .when_some(filter.image.as_deref(), |query, image| {
            query.filter(Server::image.contains(image))
        })
        .when_some(filter.external_id.as_deref(), |query, external_id| {
            query.filter(Server::external_id.contains(external_id))
        })
        .order_by(match query.sort.as_deref() {
            Some("-id") => Server::id.desc(),
            Some("uuid") => Server::uuid.asc(),
            Some("-uuid") => Server::uuid.desc(),
            _ => Server::id.asc(),
        })
        .paginate(per_page(query.per_page.as_deref())?)
        .await?;

    let fractal = Fractal::new(caller, query.include.as_deref());
    let items = transformers::servers(&fractal, "", servers.items().to_vec()).await?;
    Ok(Json(page(&servers, items)))
}

pub async fn show(
    Authenticated(caller): Authenticated<ApplicationCaller>,
    server: Server,
    Query(query): Query<ShowQuery>,
) -> laravel::Result<Json<Value>> {
    caller.authorize(Resource::Servers, Access::Read)?;
    render(caller, server, query.include.as_deref()).await
}

pub async fn render(caller: ApplicationCaller, server: Server, include: Option<&str>) -> laravel::Result<Json<Value>> {
    let fractal = Fractal::new(caller, include);
    let mut rendered = transformers::servers(&fractal, "", vec![server]).await?;
    Ok(single(rendered.remove(0)))
}

/// The same, without the `extensions` a view adds, as the old panel's lookups by external ID returned it.
pub async fn render_external(
    caller: ApplicationCaller,
    server: Server,
    include: Option<&str>,
) -> laravel::Result<Json<Value>> {
    let fractal = Fractal::new(caller, include);
    let mut rendered = transformers::servers(&fractal, "", vec![server]).await?;
    Ok(Json(rendered.remove(0)))
}

/// What a server may use. The old panel took these under `limits`.
#[laravel::input]
pub struct Limits {
    #[validate(required)]
    memory: u64,
    #[validate(required, min_value(-1))]
    swap: i64,
    #[validate(required)]
    disk: u64,
    #[validate(required, min_value(10), max_value(1000))]
    io: i32,
    #[validate(required, min_value(0))]
    cpu: i32,
    #[validate(max_length(191), regex(r"\A[0-9,\-]+\z"))]
    threads: Option<String>,
}

#[laravel::input]
pub struct FeatureLimits {
    #[validate(min_value(0))]
    pub databases: Option<i32>,
    #[validate(min_value(0))]
    pub allocations: Option<i32>,
    #[validate(min_value(0))]
    pub backups: Option<i32>,
}

#[laravel::input]
#[derive(Clone, Default)]
pub struct AllocationChoice {
    default: Option<u64>,
    #[serde(default)]
    #[validate(max_items(100))]
    additional: Vec<u64>,
}

/// Where automatic deployment may put the server, instead of the allocations given.
#[laravel::input]
pub struct DeployInput {
    #[serde(default)]
    #[validate(max_items(100))]
    locations: Vec<u64>,
    #[validate(required)]
    dedicated_ip: bool,
    #[serde(default)]
    #[validate(max_items(100))]
    port_range: Vec<String>,
    #[serde(default)]
    #[validate(max_items(100))]
    tags: Vec<String>,
}

#[laravel::input]
pub struct StoreServer {
    #[validate(max_length(191), unique(Server::external_id))]
    external_id: Option<String>,
    #[validate(required, max_length(191))]
    name: String,
    description: Option<String>,
    #[validate(required, exists(User::id))]
    user: u64,
    #[validate(required, exists(Egg::id))]
    egg: u64,
    #[validate(required, max_length(191), regex(r"\A~?[\w./\-:@ ]*\z"))]
    docker_image: String,
    #[validate(required)]
    startup: String,
    #[validate(present)]
    environment: Map<String, Value>,
    skip_scripts: Option<bool>,
    oom_disabled: Option<bool>,
    #[validate(required)]
    limits: Limits,
    #[validate(required)]
    feature_limits: FeatureLimits,
    allocation: Option<AllocationChoice>,
    deploy: Option<DeployInput>,
    start_on_completion: Option<bool>,
    include: Option<String>,
}

impl ValidatesRequest for StoreServer {
    async fn authorize(request: &Request) -> laravel::Result<bool> {
        may_write(request, Resource::Servers).await
    }
}

/// Make a server on the allocations given, or let automatic deployment pick one, then have Wings install it.
pub async fn store(
    Authenticated(caller): Authenticated<ApplicationCaller>,
    Query(query): Query<ShowQuery>,
    Valid(input): Valid<StoreServer>,
) -> laravel::Result<(StatusCode, Json<Value>)> {
    let mut invalid = InvalidInput::new();
    let tags = match &input.deploy {
        Some(deploy) => deploy_tags("deploy.tags", &deploy.tags, &mut invalid).await?,
        None => Vec::new(),
    };
    let choice = input.allocation.clone().unwrap_or_default();
    if input.deploy.is_none() && choice.default.is_none() {
        invalid.add("allocation.default", "The allocation.default field is required.");
    }
    if !invalid.is_empty() {
        return Err(invalid.into());
    }

    let egg = Egg::query()
        .filter(Egg::id.eq(input.egg))
        .with(Egg::variables)
        .first_or_fail()
        .await?;
    let mut variables = egg.variables.to_vec();
    variables.sort_by_key(|variable| (variable.sort_order, variable.id));
    let values = resolve_environment(
        &variables,
        &environment(&input.environment),
        |variable| variable.default_value.clone(),
        |_| true,
    )?;

    let (primary, additional) = match &input.deploy {
        Some(deploy) => {
            let (ports, ranges) = port_range(&deploy.port_range)?;
            let deployment = Deployment {
                location_ids: &deploy.locations,
                ports: &ports,
                ranges: &ranges,
                dedicated_ip: deploy.dedicated_ip,
            };
            // Nodes here aren't reserved for deployment tags, so asking for any leaves none.
            let found = if tags.is_empty() {
                servers::deploy(input.limits.memory, input.limits.disk, &deployment).await?
            } else {
                Err(Undeployable::NoNode)
            };
            match found {
                Ok(allocation) => (allocation, Vec::new()),
                Err(Undeployable::NoNode) => return Err(no_viable_node()),
                Err(Undeployable::NoAllocation) => {
                    return Err(api_error(
                        "NoViableAllocationException",
                        StatusCode::BAD_REQUEST,
                        "No allocations satisfying the requirements for automatic deployment were found.",
                    ));
                }
            }
        }
        None => {
            let primary = unassigned("allocation.default", choice.default.unwrap_or_default()).await?;
            let mut additional = Vec::new();
            for (index, id) in choice.additional.iter().enumerate() {
                if *id != primary.id && !additional.iter().any(|other: &Allocation| other.id == *id) {
                    additional.push(unassigned(&format!("allocation.additional.{index}"), *id).await?);
                }
            }
            (primary, additional)
        }
    };

    let server = servers::create(NewServer {
        name: input.name.clone(),
        description: input.description.clone().unwrap_or_default(),
        external_id: input.external_id.clone().filter(|id| !id.trim().is_empty()),
        owner_id: input.user,
        egg_id: egg.id,
        image: input.docker_image.clone(),
        startup: input.startup.clone(),
        skip_scripts: input.skip_scripts.unwrap_or(false),
        oom_disabled: input.oom_disabled.unwrap_or(true),
        memory: input.limits.memory,
        swap: input.limits.swap,
        disk: input.limits.disk,
        io: input.limits.io,
        cpu: input.limits.cpu,
        threads: input.limits.threads.clone().filter(|threads| !threads.is_empty()),
        allocation_limit: input.feature_limits.allocations.unwrap_or(0),
        database_limit: input.feature_limits.databases.unwrap_or(0),
        backup_limit: input.feature_limits.backups.unwrap_or(0),
        variables: values,
        primary,
        additional,
        start_on_completion: input.start_on_completion.unwrap_or(false),
    })
    .await?;

    let include = write_include(query.include.as_deref(), input.include.as_deref());
    let Json(rendered) = render(caller, server, include).await?;
    Ok((StatusCode::CREATED, Json(rendered)))
}

/// Environment values as text, as the old panel cast them: `true` is `1` and `false` or `null` is empty.
pub fn environment(sent: &Map<String, Value>) -> HashMap<String, String> {
    sent.iter()
        .map(|(name, value)| {
            let text = match value {
                Value::String(text) => text.clone(),
                Value::Bool(true) => "1".to_owned(),
                Value::Bool(false) | Value::Null => String::new(),
                other => other.to_string(),
            };
            (name.clone(), text)
        })
        .collect()
}

/// Single ports, and inclusive ranges of them.
type Ports = (Vec<u16>, Vec<(u16, u16)>);

/// The ports and port ranges automatic deployment may use, like `25565` and `25565-25600`.
fn port_range(specs: &[String]) -> laravel::Result<Ports> {
    let mut ports = Vec::new();
    let mut ranges = Vec::new();
    for spec in specs.iter().map(|spec| spec.trim()) {
        if let Ok(port) = spec.parse::<u16>() {
            ports.push(port);
        } else if let Some((start, end)) = spec.split_once('-')
            && let (Ok(start), Ok(end)) = (start.parse::<u16>(), end.parse::<u16>())
        {
            if start.abs_diff(end) > 1000 {
                return Err(laravel::abort_with(
                    400,
                    "Adding more than 1000 ports in a single range at once is not supported.",
                ));
            }
            ranges.push((start.min(end), start.max(end)));
        }
    }

    Ok((ports, ranges))
}

/// The allocation, which no server may be using yet.
async fn unassigned(field: &str, id: u64) -> laravel::Result<Allocation> {
    match Allocation::find(id).await? {
        Some(allocation) if allocation.server_id.is_none() => Ok(allocation),
        _ => invalid!(field => format!("The selected {field} is invalid.")),
    }
}

fn no_viable_node() -> laravel::Error {
    api_error(
        "NoViableNodeException",
        StatusCode::BAD_REQUEST,
        "No nodes satisfying the requirements specified for automatic deployment could be found.",
    )
}

/// Delete a server, its files on the node and its databases. `DELETE /servers/{server}/force` deletes it even
/// when Wings can't be reached.
pub async fn destroy(
    Authenticated(caller): Authenticated<ApplicationCaller>,
    server: Server,
) -> laravel::Result<NoContent> {
    caller.authorize(Resource::Servers, Access::Write)?;
    servers::delete(server, false).await?;

    Ok(NoContent)
}

pub async fn force_destroy(
    Authenticated(caller): Authenticated<ApplicationCaller>,
    server: Server,
) -> laravel::Result<NoContent> {
    caller.authorize(Resource::Servers, Access::Write)?;
    servers::delete(server, true).await?;

    Ok(NoContent)
}
