use laravel::http::NoContent;
use laravel::model::{create, update};
use laravel::pagination::Paginator;
use laravel::prelude::*;
use laravel::str::Uuid;
use laravel::validation::invalid;
use serde::Serialize;
use utoipa::ToSchema;

use crate::models::{Egg, Mount, Node};
use crate::openapi::Page;

pub mod eggs;
pub mod nodes;

/// A mount as it's listed.
#[derive(Serialize, ToSchema)]
pub struct MountSummary {
    pub id: u64,
    #[schema(value_type = String, format = Uuid)]
    pub uuid: Uuid,
    pub name: String,
    pub description: Option<String>,
    pub source: String,
    pub target: String,
    pub read_only: bool,
    pub user_mountable: bool,
    pub eggs_count: u64,
    pub nodes_count: u64,
}

impl From<Mount> for MountSummary {
    fn from(mount: Mount) -> Self {
        Self {
            id: mount.id,
            uuid: mount.uuid,
            eggs_count: mount.eggs.count(),
            nodes_count: mount.nodes.count(),
            name: mount.name,
            description: mount.description,
            source: mount.source,
            target: mount.target,
            read_only: mount.read_only,
            user_mountable: mount.user_mountable,
        }
    }
}

#[derive(Serialize, ToSchema)]
pub struct MountedOn {
    pub id: u64,
    pub name: String,
}

/// A mount with the eggs and nodes it's available to.
#[derive(Serialize, ToSchema)]
pub struct MountResource {
    pub id: u64,
    #[schema(value_type = String, format = Uuid)]
    pub uuid: Uuid,
    pub name: String,
    pub description: Option<String>,
    pub source: String,
    pub target: String,
    pub read_only: bool,
    pub user_mountable: bool,
    pub eggs: Vec<MountedOn>,
    pub nodes: Vec<MountedOn>,
}

#[laravel::query]
pub struct MountFilters {
    /// Matches the name, the source or the target.
    search: Option<String>,
    #[default = 50]
    #[validate(min_value(1), max_value(100))]
    per_page: u64,
}

#[utoipa::path(
    get,
    path = "/api/v1/admin/mounts", operation_id = "listMounts",
    tag = "admin",
    params(
        ("search" = Option<String>, Query, description = "Matches the name, the source or the target"),
        ("page" = Option<u64>, Query, description = "Page number, from 1"),
        ("per_page" = Option<u64>, Query, description = "Mounts per page, 1 to 100 (default 50)"),
    ),
    responses((status = 200, body = Page<MountSummary>))
)]
pub async fn index(Query(filters): Query<MountFilters>) -> laravel::Result<Json<Paginator<MountSummary>>> {
    let search = filters
        .search
        .as_deref()
        .map(str::trim)
        .filter(|search| !search.is_empty());

    let mounts = Mount::query()
        .when_some(search, |query, search| {
            query.filter(Mount::name.contains(search) | Mount::source.contains(search) | Mount::target.contains(search))
        })
        .with_count(Mount::eggs)
        .with_count(Mount::nodes)
        .order_by(Mount::name)
        .order_by(Mount::id)
        .paginate(filters.per_page)
        .await?
        .map(MountSummary::from);

    Ok(Json(mounts))
}

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct MountInput {
    #[validate(required, min_length(2), max_length(64))]
    name: String,
    #[validate(max_length(191))]
    description: Option<String>,
    /// A directory on the node, like `/mnt/maps`.
    #[validate(required, max_length(191))]
    source: String,
    /// Where it appears inside the server's container, like `/mnt/maps`.
    #[validate(required, max_length(191))]
    target: String,
    read_only: bool,
    /// Server owners may add it to their own servers.
    user_mountable: bool,
}

/// The checked and normalized fields of a mount.
struct Checked {
    name: String,
    description: Option<String>,
    source: String,
    target: String,
}

impl MountInput {
    async fn check(&self, ignore: Option<u64>) -> laravel::Result<Checked> {
        let name = self.name.trim().to_owned();
        let taken = Mount::query()
            .filter(Mount::name.eq(&name))
            .when_some(ignore, |query, id| query.filter(Mount::id.ne(id)))
            .exists()
            .await?;
        if taken {
            invalid!(name => "Another mount has this name.");
        }
        let source = match Mount::check_source(&self.source) {
            Ok(source) => source,
            Err(message) => invalid!(source => message),
        };
        let target = match Mount::check_target(&self.target) {
            Ok(target) => target,
            Err(message) => invalid!(target => message),
        };

        Ok(Checked {
            name,
            description: self
                .description
                .clone()
                .filter(|description| !description.trim().is_empty()),
            source,
            target,
        })
    }
}

#[utoipa::path(
    post,
    path = "/api/v1/admin/mounts", operation_id = "createMount",
    tag = "admin",
    request_body = MountInput,
    responses((status = 201, body = MountResource), (status = 422))
)]
pub async fn store(Valid(input): Valid<MountInput>) -> laravel::Result<(StatusCode, Json<MountResource>)> {
    let checked = input.check(None).await?;
    let mount = create!(Mount {
        uuid: laravel::str::uuid(),
        name: checked.name,
        description: checked.description,
        source: checked.source,
        target: checked.target,
        read_only: input.read_only,
        user_mountable: input.user_mountable,
    })
    .await?;

    Ok((StatusCode::CREATED, Json(find(mount.id).await?)))
}

#[utoipa::path(
    get,
    path = "/api/v1/admin/mounts/{mount}", operation_id = "getMount",
    tag = "admin",
    params(("mount" = u64, Path)),
    responses((status = 200, body = MountResource), (status = 404))
)]
pub async fn show(mount: Mount) -> laravel::Result<Json<MountResource>> {
    Ok(Json(find(mount.id).await?))
}

/// Change a mount. Nodes allow the new source once their Wings configuration is updated.
#[utoipa::path(
    put,
    path = "/api/v1/admin/mounts/{mount}", operation_id = "updateMount",
    tag = "admin",
    params(("mount" = u64, Path)),
    request_body = MountInput,
    responses((status = 200, body = MountResource), (status = 404), (status = 422))
)]
pub async fn update(mut mount: Mount, Valid(input): Valid<MountInput>) -> laravel::Result<Json<MountResource>> {
    let checked = input.check(Some(mount.id)).await?;
    update!(mount {
        name: checked.name,
        description: checked.description,
        source: checked.source,
        target: checked.target,
        read_only: input.read_only,
        user_mountable: input.user_mountable,
    })
    .await?;

    Ok(Json(find(mount.id).await?))
}

#[utoipa::path(
    delete,
    path = "/api/v1/admin/mounts/{mount}", operation_id = "deleteMount",
    tag = "admin",
    params(("mount" = u64, Path)),
    responses((status = 204), (status = 404))
)]
pub async fn destroy(mount: Mount) -> laravel::Result<NoContent> {
    Mount::query().filter(Mount::id.eq(mount.id)).delete().await?;

    Ok(NoContent)
}

pub async fn find(id: u64) -> laravel::Result<MountResource> {
    let mount = Mount::query()
        .filter(Mount::id.eq(id))
        .with((Mount::eggs, Mount::nodes))
        .first_or_fail()
        .await?;
    let mut eggs: Vec<MountedOn> = mount
        .eggs
        .iter()
        .map(|egg: &Egg| MountedOn {
            id: egg.id,
            name: egg.name.clone(),
        })
        .collect();
    let mut nodes: Vec<MountedOn> = mount
        .nodes
        .iter()
        .map(|node: &Node| MountedOn {
            id: node.id,
            name: node.name.clone(),
        })
        .collect();
    eggs.sort_by(|a, b| a.name.cmp(&b.name));
    nodes.sort_by(|a, b| a.name.cmp(&b.name));

    Ok(MountResource {
        id: mount.id,
        uuid: mount.uuid,
        name: mount.name,
        description: mount.description,
        source: mount.source,
        target: mount.target,
        read_only: mount.read_only,
        user_mountable: mount.user_mountable,
        eggs,
        nodes,
    })
}
