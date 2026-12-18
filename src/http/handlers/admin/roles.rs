//! Admin roles, which give staff some of the admin area without making them root admins.

use laravel::auth::Authenticated;
use laravel::db::Json as JsonColumn;
use laravel::http::NoContent;
use laravel::model::{create, update};
use laravel::prelude::*;
use laravel::time::Timestamp;
use laravel::validation::ValidRequest;
use serde::Serialize;
use utoipa::ToSchema;

use crate::activity::Activity;
use crate::models::{Access, AdminPermissions, AdminRole, User};

#[derive(Serialize, ToSchema)]
pub struct RoleResource {
    pub id: u64,
    pub name: String,
    pub description: Option<String>,
    pub permissions: AdminPermissions,
    /// How many users have the role.
    pub users_count: u64,
    #[schema(value_type = String, format = DateTime)]
    pub created_at: Timestamp,
    #[schema(value_type = String, format = DateTime)]
    pub updated_at: Timestamp,
}

impl From<AdminRole> for RoleResource {
    fn from(role: AdminRole) -> Self {
        Self {
            id: role.id,
            users_count: role.users.count(),
            name: role.name,
            description: role.description,
            permissions: role.permissions.0,
            created_at: role.created_at,
            updated_at: role.updated_at,
        }
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/admin/roles", operation_id = "listRoles",
    tag = "admin",
    responses((status = 200, body = Vec<RoleResource>))
)]
pub async fn index() -> laravel::Result<Json<Vec<RoleResource>>> {
    let roles = AdminRole::query()
        .with_count(AdminRole::users)
        .order_by(AdminRole::name)
        .get()
        .await?;

    Ok(Json(roles.into_iter().map(RoleResource::from).collect()))
}

/// What the role allows in each admin area. Areas left out get no access.
#[laravel::input]
#[derive(ToSchema)]
pub struct PermissionsInput {
    #[serde(default)]
    users: Access,
    #[serde(default)]
    servers: Access,
    /// Nodes and their allocations.
    #[serde(default)]
    nodes: Access,
    #[serde(default)]
    locations: Access,
    /// Eggs and the tags that group them.
    #[serde(default)]
    eggs: Access,
    #[serde(default)]
    mounts: Access,
    #[serde(default)]
    database_hosts: Access,
    #[serde(default)]
    settings: Access,
    /// Open any server's console, files and everything else, as its owner can.
    #[serde(default)]
    access_servers: bool,
}

impl From<&PermissionsInput> for AdminPermissions {
    fn from(input: &PermissionsInput) -> Self {
        Self {
            users: input.users,
            servers: input.servers,
            nodes: input.nodes,
            locations: input.locations,
            eggs: input.eggs,
            mounts: input.mounts,
            database_hosts: input.database_hosts,
            settings: input.settings,
            access_servers: input.access_servers,
        }
    }
}

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct StoreRole {
    #[validate(required, max_length(64), unique(AdminRole::name))]
    name: String,
    #[validate(max_length(191))]
    description: Option<String>,
    #[validate(required)]
    permissions: PermissionsInput,
}

#[utoipa::path(
    post,
    path = "/api/v1/admin/roles", operation_id = "createRole",
    tag = "admin",
    request_body = StoreRole,
    responses((status = 201, body = RoleResource), (status = 422))
)]
pub async fn store(
    Authenticated(admin): Authenticated<User>,
    input: ValidRequest<StoreRole>,
) -> laravel::Result<(StatusCode, Json<RoleResource>)> {
    let role = create!(AdminRole {
        name: input.name.trim(),
        description: description(input.description.as_deref()),
        permissions: JsonColumn(AdminPermissions::from(&input.permissions)),
    })
    .await?;

    Activity::event("admin:role.create", input.request())
        .actor(&admin)
        .property("name", &role.name)
        .log()
        .await?;

    Ok((StatusCode::CREATED, Json(find(role.id).await?)))
}

#[utoipa::path(
    get,
    path = "/api/v1/admin/roles/{admin_role}", operation_id = "getRole",
    tag = "admin",
    params(("admin_role" = u64, Path)),
    responses((status = 200, body = RoleResource), (status = 404))
)]
pub async fn show(role: AdminRole) -> laravel::Result<Json<RoleResource>> {
    Ok(Json(find(role.id).await?))
}

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct UpdateRole {
    #[validate(required, max_length(64), unique(AdminRole::name, ignore = route("admin_role")))]
    name: String,
    #[validate(max_length(191))]
    description: Option<String>,
    #[validate(required)]
    permissions: PermissionsInput,
}

/// Change a role. Its users get the new permissions on their next request.
#[utoipa::path(
    put,
    path = "/api/v1/admin/roles/{admin_role}", operation_id = "updateRole",
    tag = "admin",
    params(("admin_role" = u64, Path)),
    request_body = UpdateRole,
    responses((status = 200, body = RoleResource), (status = 404), (status = 422))
)]
pub async fn update(
    Authenticated(admin): Authenticated<User>,
    mut role: AdminRole,
    input: ValidRequest<UpdateRole>,
) -> laravel::Result<Json<RoleResource>> {
    update!(role {
        name: input.name.trim(),
        description: description(input.description.as_deref()),
        permissions: JsonColumn(AdminPermissions::from(&input.permissions)),
    })
    .await?;

    Activity::event("admin:role.update", input.request())
        .actor(&admin)
        .property("name", &role.name)
        .log()
        .await?;

    Ok(Json(find(role.id).await?))
}

/// Delete a role. Its users lose what it gave them.
#[utoipa::path(
    delete,
    path = "/api/v1/admin/roles/{admin_role}", operation_id = "deleteRole",
    tag = "admin",
    params(("admin_role" = u64, Path)),
    responses((status = 204), (status = 404))
)]
pub async fn destroy(
    Authenticated(admin): Authenticated<User>,
    role: AdminRole,
    request: Request,
) -> laravel::Result<NoContent> {
    AdminRole::query().filter(AdminRole::id.eq(role.id)).delete().await?;

    Activity::event("admin:role.delete", &request)
        .actor(&admin)
        .property("name", &role.name)
        .log()
        .await?;

    Ok(NoContent)
}

fn description(description: Option<&str>) -> Option<&str> {
    description.map(str::trim).filter(|description| !description.is_empty())
}

async fn find(id: u64) -> laravel::Result<RoleResource> {
    let role = AdminRole::query()
        .filter(AdminRole::id.eq(id))
        .with_count(AdminRole::users)
        .first_or_fail()
        .await?;

    Ok(RoleResource::from(role))
}
