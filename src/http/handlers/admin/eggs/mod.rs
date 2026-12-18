use laravel::db::Json as JsonColumn;
use laravel::http::NoContent;
use laravel::model::{create, update};
use laravel::pagination::Paginator;
use laravel::prelude::*;
use laravel::str::Uuid;
use laravel::time::Timestamp;
use laravel::validation::invalid;
use serde::Serialize;
use utoipa::ToSchema;

use crate::models::{DockerImage, Egg, EggIcon, EggKind, EggVariable, Server, Tag};
use crate::openapi::Page;

pub mod catalog;
pub mod export;
pub mod import;
pub mod variable_order;
pub mod variables;

#[derive(Serialize, ToSchema)]
pub struct EggTag {
    pub id: u64,
    pub name: String,
    pub slug: String,
    pub color: Option<String>,
}

impl From<&Tag> for EggTag {
    fn from(tag: &Tag) -> Self {
        Self {
            id: tag.id,
            name: tag.name.clone(),
            slug: tag.slug.clone(),
            color: tag.color.clone(),
        }
    }
}

/// An egg as it's listed.
#[derive(Serialize, ToSchema)]
pub struct EggSummary {
    pub id: u64,
    #[schema(value_type = String, format = Uuid)]
    pub uuid: Uuid,
    pub kind: EggKind,
    pub name: String,
    pub description: Option<String>,
    pub icon: Option<EggIcon>,
    pub author: String,
    pub tags: Vec<EggTag>,
    pub docker_images: Vec<DockerImage>,
    #[schema(value_type = String, format = DateTime)]
    pub updated_at: Timestamp,
}

impl From<Egg> for EggSummary {
    fn from(egg: Egg) -> Self {
        Self {
            id: egg.id,
            uuid: egg.uuid,
            kind: egg.kind,
            icon: egg.display_icon(),
            tags: egg.tags.iter().map(EggTag::from).collect(),
            name: egg.name,
            description: egg.description,
            author: egg.author,
            docker_images: egg.docker_images.0,
            updated_at: egg.updated_at,
        }
    }
}

#[derive(Serialize, ToSchema)]
pub struct EggVariableResource {
    pub id: u64,
    pub name: String,
    pub description: String,
    pub env_variable: String,
    pub default_value: String,
    pub user_viewable: bool,
    pub user_editable: bool,
    /// Laravel-style rules, like `required|string|max:20`.
    pub rules: String,
    pub sort_order: i32,
}

impl From<EggVariable> for EggVariableResource {
    fn from(variable: EggVariable) -> Self {
        Self {
            id: variable.id,
            name: variable.name,
            description: variable.description,
            env_variable: variable.env_variable,
            default_value: variable.default_value,
            user_viewable: variable.user_viewable,
            user_editable: variable.user_editable,
            rules: variable.rules,
            sort_order: variable.sort_order,
        }
    }
}

/// Everything about an egg.
#[derive(Serialize, ToSchema)]
pub struct EggResource {
    pub id: u64,
    #[schema(value_type = String, format = Uuid)]
    pub uuid: Uuid,
    pub kind: EggKind,
    pub name: String,
    pub description: Option<String>,
    pub icon: Option<EggIcon>,
    pub author: String,
    pub tags: Vec<EggTag>,
    pub docker_images: Vec<DockerImage>,
    pub features: Vec<String>,
    pub file_denylist: Vec<String>,
    pub update_url: Option<String>,
    pub startup: String,
    #[schema(value_type = Object)]
    pub config_files: serde_json::Value,
    #[schema(value_type = Object)]
    pub config_startup: serde_json::Value,
    #[schema(value_type = Object)]
    pub config_logs: serde_json::Value,
    pub config_stop: Option<String>,
    pub script_install: Option<String>,
    pub script_entry: String,
    pub script_container: String,
    pub script_is_privileged: bool,
    pub force_outgoing_ip: bool,
    pub variables: Vec<EggVariableResource>,
    #[schema(value_type = String, format = DateTime)]
    pub created_at: Timestamp,
    #[schema(value_type = String, format = DateTime)]
    pub updated_at: Timestamp,
}

#[laravel::query]
pub struct EggFilters {
    /// Matches the name or the author.
    search: Option<String>,
    /// A tag's slug.
    tag: Option<String>,
    #[default = 50]
    #[validate(min_value(1), max_value(100))]
    per_page: u64,
}

#[utoipa::path(
    get,
    path = "/api/v1/admin/eggs", operation_id = "listEggs",
    tag = "admin",
    params(
        ("search" = Option<String>, Query, description = "Matches the name or the author"),
        ("tag" = Option<String>, Query, description = "A tag's slug"),
        ("page" = Option<u64>, Query, description = "Page number, from 1"),
        ("per_page" = Option<u64>, Query, description = "Eggs per page, 1 to 100 (default 50)"),
    ),
    responses((status = 200, body = Page<EggSummary>))
)]
pub async fn index(Query(filters): Query<EggFilters>) -> laravel::Result<Json<Paginator<EggSummary>>> {
    let search = filters
        .search
        .as_deref()
        .map(str::trim)
        .filter(|search| !search.is_empty());

    let eggs = Egg::query()
        .when_some(search, |query, search| {
            query.filter(Egg::name.contains(search) | Egg::author.contains(search))
        })
        .when_some(filters.tag.as_deref(), |query, slug| {
            query.filter(Egg::tags.exists_where(Tag::slug.eq(slug)))
        })
        .with(Egg::tags)
        .order_by(Egg::name)
        .order_by(Egg::id)
        .paginate(filters.per_page)
        .await?
        .map(EggSummary::from);

    Ok(Json(eggs))
}

/// An egg's settings. Creating and updating take the full set; variables are managed on their own.
#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct EggInput {
    kind: Option<EggKind>,
    #[validate(required, max_length(191))]
    name: String,
    #[validate(required, max_length(191))]
    author: String,
    #[validate(max_length(10000))]
    description: Option<String>,
    /// The built-in icon for this egg's servers. Empty for none.
    icon: Option<EggIcon>,
    /// The first image is the default.
    #[validate(bail, required, max_items(50))]
    docker_images: Vec<DockerImage>,
    #[validate(required, max_length(10000))]
    startup: String,
    #[serde(default)]
    #[validate(max_items(50))]
    features: Vec<String>,
    #[serde(default)]
    #[validate(max_items(500))]
    file_denylist: Vec<String>,
    #[validate(url)]
    update_url: Option<String>,
    /// Files Wings edits before each start, keyed by path.
    #[schema(value_type = Object)]
    config_files: serde_json::Value,
    /// How Wings tells the server has started, like `{"done": ")! For help, type "}`.
    #[schema(value_type = Object)]
    config_startup: serde_json::Value,
    #[schema(value_type = Object)]
    config_logs: serde_json::Value,
    /// The console command that stops the server, or `^C` to send SIGINT.
    #[validate(max_length(191))]
    config_stop: Option<String>,
    script_install: Option<String>,
    #[validate(required, max_length(191))]
    script_container: String,
    #[validate(required, max_length(191))]
    script_entry: String,
    script_is_privileged: bool,
    force_outgoing_ip: bool,
    #[serde(default)]
    #[validate(bail, max_items(50), each(exists(Tag::id)))]
    tag_ids: Vec<u64>,
}

impl EggInput {
    fn check(&self) -> laravel::Result<()> {
        if self.docker_images.is_empty() {
            invalid!(docker_images => "Add at least one Docker image.");
        }
        if !self.config_files.is_object() {
            invalid!(config_files => "Must be a JSON object.");
        }
        if !self.config_startup.is_object() {
            invalid!(config_startup => "Must be a JSON object.");
        }
        if !self.config_logs.is_object() {
            invalid!(config_logs => "Must be a JSON object.");
        }

        Ok(())
    }
}

fn blank(value: Option<String>) -> Option<String> {
    value.filter(|value| !value.trim().is_empty())
}

#[utoipa::path(
    post,
    path = "/api/v1/admin/eggs", operation_id = "createEgg",
    tag = "admin",
    request_body = EggInput,
    responses((status = 201, body = EggResource), (status = 422))
)]
pub async fn store(Valid(input): Valid<EggInput>) -> laravel::Result<(StatusCode, Json<EggResource>)> {
    input.check()?;

    let egg = create!(Egg {
        uuid: laravel::str::uuid(),
        kind: input.kind.unwrap_or(EggKind::Game),
        name: input.name.trim(),
        author: input.author.trim(),
        description: blank(input.description),
        icon: input.icon,
        docker_images: JsonColumn(input.docker_images),
        startup: input.startup,
        features: JsonColumn(input.features),
        file_denylist: JsonColumn(input.file_denylist),
        update_url: blank(input.update_url),
        config_files: input.config_files,
        config_startup: input.config_startup,
        config_logs: input.config_logs,
        config_stop: blank(input.config_stop),
        script_install: blank(input.script_install),
        script_container: input.script_container,
        script_entry: input.script_entry,
        script_is_privileged: input.script_is_privileged,
        force_outgoing_ip: input.force_outgoing_ip,
    })
    .await?;
    egg.tags().sync(&input.tag_ids).await?;

    Ok((StatusCode::CREATED, Json(find(egg.id).await?)))
}

#[utoipa::path(
    get,
    path = "/api/v1/admin/eggs/{egg}", operation_id = "getEgg",
    tag = "admin",
    params(("egg" = u64, Path)),
    responses((status = 200, body = EggResource), (status = 404))
)]
pub async fn show(egg: Egg) -> laravel::Result<Json<EggResource>> {
    Ok(Json(find(egg.id).await?))
}

#[utoipa::path(
    put,
    path = "/api/v1/admin/eggs/{egg}", operation_id = "updateEgg",
    tag = "admin",
    params(("egg" = u64, Path)),
    request_body = EggInput,
    responses((status = 200, body = EggResource), (status = 404), (status = 422))
)]
pub async fn update(mut egg: Egg, Valid(input): Valid<EggInput>) -> laravel::Result<Json<EggResource>> {
    input.check()?;

    let kind = input.kind.unwrap_or(egg.kind);
    update!(egg {
        kind,
        name: input.name.trim(),
        author: input.author.trim(),
        description: blank(input.description),
        icon: input.icon,
        docker_images: JsonColumn(input.docker_images),
        startup: input.startup,
        features: JsonColumn(input.features),
        file_denylist: JsonColumn(input.file_denylist),
        update_url: blank(input.update_url),
        config_files: input.config_files,
        config_startup: input.config_startup,
        config_logs: input.config_logs,
        config_stop: blank(input.config_stop),
        script_install: blank(input.script_install),
        script_container: input.script_container,
        script_entry: input.script_entry,
        script_is_privileged: input.script_is_privileged,
        force_outgoing_ip: input.force_outgoing_ip,
    })
    .await?;
    egg.tags().sync(&input.tag_ids).await?;

    Ok(Json(find(egg.id).await?))
}

/// Delete an egg and its variables.
#[utoipa::path(
    delete,
    path = "/api/v1/admin/eggs/{egg}", operation_id = "deleteEgg",
    tag = "admin",
    params(("egg" = u64, Path)),
    responses((status = 204), (status = 404), (status = 409, description = "Servers use the egg"))
)]
pub async fn destroy(egg: Egg) -> laravel::Result<NoContent> {
    if Server::query().filter(Server::egg_id.eq(egg.id)).exists().await? {
        return Err(laravel::abort_with(
            409,
            "Servers use this egg. Change their egg or delete them first.",
        ));
    }
    Egg::query().filter(Egg::id.eq(egg.id)).delete().await?;

    Ok(NoContent)
}

/// The egg's variables, in their display order.
pub async fn ordered_variables(egg_id: u64) -> laravel::Result<Vec<EggVariable>> {
    EggVariable::query()
        .filter(EggVariable::egg_id.eq(egg_id))
        .order_by(EggVariable::sort_order)
        .order_by(EggVariable::id)
        .get()
        .await
}

pub async fn find(id: u64) -> laravel::Result<EggResource> {
    let egg = Egg::query()
        .filter(Egg::id.eq(id))
        .with(Egg::tags)
        .first_or_fail()
        .await?;
    let variables = ordered_variables(egg.id).await?;

    Ok(EggResource {
        id: egg.id,
        uuid: egg.uuid,
        kind: egg.kind,
        tags: egg.tags.iter().map(EggTag::from).collect(),
        name: egg.name,
        description: egg.description,
        icon: egg.icon,
        author: egg.author,
        docker_images: egg.docker_images.0,
        features: egg.features.0,
        file_denylist: egg.file_denylist.0,
        update_url: egg.update_url,
        startup: egg.startup,
        config_files: egg.config_files,
        config_startup: egg.config_startup,
        config_logs: egg.config_logs,
        config_stop: egg.config_stop,
        script_install: egg.script_install,
        script_entry: egg.script_entry,
        script_container: egg.script_container,
        script_is_privileged: egg.script_is_privileged,
        force_outgoing_ip: egg.force_outgoing_ip,
        variables: variables.into_iter().map(EggVariableResource::from).collect(),
        created_at: egg.created_at,
        updated_at: egg.updated_at,
    })
}
