use laravel::auth::Authenticated;
use laravel::pagination::Paginator;
use laravel::prelude::*;
use laravel::validation::InvalidInput;
use serde_json::Value;

use crate::http::fractal::errors::api_error;
use crate::http::fractal::{Fractal, list, page, per_page, transformers};
use crate::http::guards::ApplicationCaller;
use crate::models::{Access, Egg, Node, Resource, Tag};

#[laravel::query]
pub struct DeployableQuery {
    include: Option<String>,
    memory: Option<String>,
    disk: Option<String>,
    #[default]
    location_ids: Vec<u64>,
    #[default]
    tags: Vec<String>,
    egg: Option<u64>,
    page: Option<u64>,
    per_page: Option<String>,
}

/// Nodes a server of this size could be deployed on. Without `page`, every one of them, unpaginated.
pub async fn index(
    Authenticated(caller): Authenticated<ApplicationCaller>,
    Query(query): Query<DeployableQuery>,
) -> laravel::Result<Json<Value>> {
    caller.authorize(Resource::Nodes, Access::Read)?;
    let mut invalid = InvalidInput::new();
    let memory = megabytes(query.memory.as_deref(), "memory", &mut invalid);
    let disk = megabytes(query.disk.as_deref(), "disk", &mut invalid);
    if let Some(egg) = query.egg
        && Egg::find(egg).await?.is_none()
    {
        invalid.add("egg", "The selected egg is invalid.");
    }
    let tags = deploy_tags("tags", &query.tags, &mut invalid).await?;
    if !invalid.is_empty() {
        return Err(invalid.into());
    }

    let mut nodes = Node::viable(memory, disk, &query.location_ids).await?;
    // Nodes here aren't reserved for deployment tags, so asking for any leaves none.
    if !tags.is_empty() {
        nodes.clear();
    }
    nodes.sort_by_key(|node| node.id);
    if nodes.is_empty() {
        return Err(api_error(
            "NoViableNodeException",
            StatusCode::BAD_REQUEST,
            "No nodes satisfying the requirements specified for automatic deployment could be found.",
        ));
    }

    let fractal = Fractal::new(caller, query.include.as_deref());
    let Some(current) = query.page.filter(|page| *page > 0) else {
        return Ok(Json(list(transformers::nodes(&fractal, "", nodes).await?)));
    };
    let size = per_page(query.per_page.as_deref())?;
    let total = nodes.len() as u64;
    let start = usize::try_from((current - 1).saturating_mul(size)).unwrap_or(usize::MAX);
    let on_page: Vec<Node> = nodes
        .into_iter()
        .skip(start)
        .take(usize::try_from(size).unwrap_or(100))
        .collect();
    let paginator = Paginator::new(on_page.clone(), total, size, current);
    let items = transformers::nodes(&fractal, "", on_page).await?;

    Ok(Json(page(&paginator, items)))
}

/// The tags these IDs or slugs name. One that names none is an error, unless it's only digits, which the old
/// panel let through.
pub(super) async fn deploy_tags(
    field: &str,
    submitted: &[String],
    invalid: &mut InvalidInput,
) -> laravel::Result<Vec<Tag>> {
    let mut wanted: Vec<&str> = Vec::new();
    for tag in submitted.iter().map(|tag| tag.trim()).filter(|tag| !tag.is_empty()) {
        if !wanted.contains(&tag) {
            wanted.push(tag);
        }
    }
    if wanted.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<u64> = wanted.iter().filter_map(|tag| tag.parse().ok()).collect();
    let slugs: Vec<String> = wanted.iter().map(|tag| tag.to_lowercase()).collect();
    let tags = Tag::query()
        .filter(Tag::id.is_in(ids) | Tag::slug.is_in(slugs))
        .get()
        .await?;

    for value in wanted {
        let known = tags
            .iter()
            .any(|tag| tag.id.to_string() == value || tag.slug.eq_ignore_ascii_case(value));
        if !known && !value.chars().all(|character| character.is_ascii_digit()) {
            invalid.add(field, format!("The node tag '{value}' does not exist."));
        }
    }

    Ok(tags)
}

fn megabytes(raw: Option<&str>, field: &str, invalid: &mut InvalidInput) -> u64 {
    match raw.map(str::trim).filter(|raw| !raw.is_empty()) {
        None => {
            invalid.add(field, format!("The {field} field is required."));
            0
        }
        Some(raw) => raw.parse::<u64>().unwrap_or_else(|_| {
            invalid.add(field, format!("The {field} field must be an integer of at least 0."));
            0
        }),
    }
}
