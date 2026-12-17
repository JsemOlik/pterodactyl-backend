//! The old panel's `/api/application` response format, which billing panels and other tools still read:
//! every resource is `{"object": "user", "attributes": {...}}`, lists are `{"object": "list", "data": [...]}`,
//! and `?include=servers,servers.node` nests related resources under `attributes.relationships`.

pub mod errors;
pub mod transformers;

use std::collections::HashSet;

use laravel::pagination::Paginator;
use laravel::prelude::*;
use laravel::time::Timestamp;
use laravel::validation::InvalidInput;
use serde_json::{Map, Value, json};

use crate::http::guards::ApplicationCaller;
use crate::models::{Access, Resource};

/// How deep `include` may nest, as in the old panel: `servers.node` works, `servers.node.location` is cut to it.
const INCLUDE_DEPTH: usize = 2;

/// What a request asked to include, and whose key decides which of it may be shown.
pub struct Fractal {
    caller: ApplicationCaller,
    includes: HashSet<String>,
}

impl Fractal {
    /// Reads `include` as the old panel did: comma-separated, trimmed, nested with dots.
    pub fn new(caller: ApplicationCaller, include: Option<&str>) -> Self {
        let mut includes = HashSet::new();
        for path in include
            .unwrap_or_default()
            .split(',')
            .map(str::trim)
            .filter(|path| !path.is_empty())
        {
            let parts: Vec<&str> = path.split('.').take(INCLUDE_DEPTH).collect();
            for depth in 1..=parts.len() {
                includes.insert(parts[..depth].join("."));
            }
        }

        Self { caller, includes }
    }

    pub fn caller(&self) -> &ApplicationCaller {
        &self.caller
    }

    /// Whether `name` was asked for at `at`, the dotted path of the resource being rendered plus a dot.
    pub fn wants(&self, at: &str, name: &str) -> bool {
        self.includes.contains(&format!("{at}{name}"))
    }

    /// Whether the key may see an include of this resource.
    pub fn can_read(&self, resource: Resource) -> bool {
        self.caller.can(resource, Access::Read)
    }
}

/// The path of an include's children, for [`Fractal::wants`].
pub fn child(at: &str, name: &str) -> String {
    format!("{at}{name}.")
}

pub fn item(object: &str, attributes: Map<String, Value>) -> Value {
    json!({ "object": object, "attributes": attributes })
}

/// What an include the key may not see, or one with nothing to show, renders as.
pub fn null_resource() -> Value {
    json!({ "object": "null_resource", "attributes": null })
}

pub fn list(items: Vec<Value>) -> Value {
    json!({ "object": "list", "data": items })
}

/// A page of resources, with the old panel's pagination meta. Its links carry only `page`.
pub fn page<T>(paginator: &Paginator<T>, items: Vec<Value>) -> Value {
    let mut links = Map::new();
    if let Some(previous) = paginator.previous_page_url() {
        links.insert("previous".into(), previous.into());
    }
    if let Some(next) = paginator.next_page_url() {
        links.insert("next".into(), next.into());
    }

    let count = items.len();
    json!({
        "object": "list",
        "data": items,
        "meta": {
            "pagination": {
                "total": paginator.total(),
                "count": count,
                "per_page": paginator.per_page(),
                "current_page": paginator.current_page(),
                "total_pages": paginator.last_page(),
                "links": links,
            },
        },
    })
}

/// A single resource as a view, store or update returns it: with the old panel's `extensions`, which this
/// panel has none of.
/// Whether the request's key may change `resource`. Writes check it before validating, as the old panel did.
pub async fn may_write(request: &Request, resource: Resource) -> laravel::Result<bool> {
    Ok(request
        .user::<ApplicationCaller>()
        .await?
        .is_some_and(|caller| caller.can(resource, Access::Write)))
}

/// The `include` of a write: the old panel read it from the query string or the body.
pub fn write_include<'a>(query: Option<&'a str>, body: Option<&'a str>) -> Option<&'a str> {
    query.or(body)
}

/// A resource just created: `201`, with a link to view it in `meta.resource`. Pass it through [`extended`] first
/// for the views that have `extensions`.
pub fn created(mut resource: Value, path: &str) -> (StatusCode, Json<Value>) {
    let url = format!(
        "{}/api/application/{path}",
        laravel::config().app.url.trim_end_matches('/')
    );
    resource["meta"] = json!({ "resource": url });

    (StatusCode::CREATED, Json(resource))
}

pub fn single(resource: Value) -> Json<Value> {
    Json(extended(resource))
}

/// The resource with the empty `extensions` the old panel's views added. Extensions themselves aren't supported.
pub fn extended(mut resource: Value) -> Value {
    if let Some(attributes) = resource.get_mut("attributes").and_then(Value::as_object_mut) {
        attributes.insert("extensions".into(), json!({}));
    }

    resource
}

/// Dates as the old panel wrote them: `2026-01-02T03:04:05+00:00`.
pub fn date(timestamp: Timestamp) -> Value {
    timestamp.strftime("%Y-%m-%dT%H:%M:%S+00:00").to_string().into()
}

/// Dates as the old panel wrote the models it returned whole, like egg variables: `2026-01-02T03:04:05.000000Z`.
pub fn model_date(timestamp: Timestamp) -> Value {
    timestamp.strftime("%Y-%m-%dT%H:%M:%S.%6fZ").to_string().into()
}

/// A list's page size: 50 unless `per_page` asks for 1 to 100. Unlike most query parameters here, a bad one
/// fails the request, as it did in the old panel.
pub fn per_page(raw: Option<&str>) -> laravel::Result<u64> {
    let Some(raw) = raw.map(str::trim).filter(|raw| !raw.is_empty()) else {
        return Ok(50);
    };
    match raw.parse::<u64>() {
        Ok(size @ 1..=100) => Ok(size),
        Ok(0) => Err(invalid_per_page("The per page field must be at least 1.")),
        Ok(_) => Err(invalid_per_page("The per page field must not be greater than 100.")),
        Err(_) => Err(invalid_per_page("The per page field must be an integer.")),
    }
}

fn invalid_per_page(message: &str) -> laravel::Error {
    InvalidInput::new().with("per_page", message).into()
}
