//! Keys for `/api/application`, which billing panels and other tools use to manage the whole panel.

use laravel::auth::Authenticated;
use laravel::db::Json as JsonColumn;
use laravel::http::NoContent;
use laravel::model::create;
use laravel::prelude::*;
use laravel::time::Timestamp;
use laravel::validation::ValidRequest;
use serde::Serialize;
use utoipa::ToSchema;

use crate::activity::Activity;
use crate::http::handlers::account::api_keys::{allowed_ips, check_expiry};
use crate::models::{Access, ApiKey, KeyKind, Scopes, User};

#[derive(Serialize, ToSchema)]
pub struct ApplicationKeyResource {
    /// The public part of the key, safe to show. The secret is never returned after creation.
    pub identifier: String,
    pub description: String,
    pub allowed_ips: Vec<String>,
    pub scopes: Scopes,
    /// The admin who made it, or who it belonged to in the old panel.
    pub owner: KeyOwner,
    #[schema(value_type = Option<String>, format = DateTime)]
    pub last_used_at: Option<Timestamp>,
    #[schema(value_type = Option<String>, format = DateTime)]
    pub expires_at: Option<Timestamp>,
    #[schema(value_type = String, format = DateTime)]
    pub created_at: Timestamp,
}

#[derive(Serialize, ToSchema)]
pub struct KeyOwner {
    pub id: u64,
    pub username: String,
}

impl ApplicationKeyResource {
    fn new(key: ApiKey, owner: &User) -> Self {
        Self {
            identifier: key.identifier,
            description: key.description,
            allowed_ips: key.allowed_ips.0,
            scopes: key.scopes.0,
            owner: KeyOwner {
                id: owner.id,
                username: owner.username.clone(),
            },
            last_used_at: key.last_used_at,
            expires_at: key.expires_at,
            created_at: key.created_at,
        }
    }
}

/// Every application key, newest first.
#[utoipa::path(
    get,
    path = "/api/v1/admin/application-keys", operation_id = "listApplicationKeys",
    tag = "admin",
    responses((status = 200, body = Vec<ApplicationKeyResource>))
)]
pub async fn index() -> laravel::Result<Json<Vec<ApplicationKeyResource>>> {
    let keys = ApiKey::query()
        .filter(ApiKey::kind.eq(KeyKind::Application))
        .order_by(ApiKey::id.desc())
        .get()
        .await?;
    let owners = User::query()
        .filter(User::id.is_in(keys.iter().map(|key| key.user_id).collect::<Vec<_>>()))
        .get()
        .await?;

    Ok(Json(
        keys.into_iter()
            .filter_map(|key| {
                let owner = owners.iter().find(|owner| owner.id == key.user_id)?;
                Some(ApplicationKeyResource::new(key, owner))
            })
            .collect(),
    ))
}

/// What a new key may do with each resource. Those left out get no access.
#[laravel::input]
#[derive(ToSchema)]
pub struct ScopesInput {
    #[serde(default)]
    servers: Access,
    #[serde(default)]
    nodes: Access,
    #[serde(default)]
    allocations: Access,
    #[serde(default)]
    users: Access,
    #[serde(default)]
    locations: Access,
    #[serde(default)]
    eggs: Access,
    #[serde(default)]
    database_hosts: Access,
    #[serde(default)]
    server_databases: Access,
}

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct StoreApplicationKey {
    #[validate(required, max_length(500))]
    description: String,
    /// IP addresses or CIDR ranges the key may be used from. Leave empty to allow any.
    #[serde(default)]
    #[validate(max_items(50))]
    allowed_ips: Vec<String>,
    #[validate(required)]
    scopes: ScopesInput,
    /// When the key stops working. Leave out for a key that doesn't expire.
    #[schema(value_type = Option<String>, format = DateTime)]
    expires_at: Option<Timestamp>,
}

#[derive(Serialize, ToSchema)]
pub struct CreatedApplicationKey {
    pub key: ApplicationKeyResource,
    /// The full token to send as `Authorization: Bearer …`. Shown once.
    pub token: String,
}

/// Create an application key. The full token is in the response and can't be retrieved again.
#[utoipa::path(
    post,
    path = "/api/v1/admin/application-keys", operation_id = "createApplicationKey",
    tag = "admin",
    request_body = StoreApplicationKey,
    responses((status = 201, body = CreatedApplicationKey), (status = 422))
)]
pub async fn store(
    Authenticated(admin): Authenticated<User>,
    input: ValidRequest<StoreApplicationKey>,
) -> laravel::Result<(StatusCode, Json<CreatedApplicationKey>)> {
    let allowed_ips = allowed_ips(&input.allowed_ips)?;
    check_expiry(input.expires_at)?;
    let scopes = &input.scopes;
    let scopes = Scopes {
        servers: scopes.servers,
        nodes: scopes.nodes,
        allocations: scopes.allocations,
        users: scopes.users,
        locations: scopes.locations,
        eggs: scopes.eggs,
        database_hosts: scopes.database_hosts,
        server_databases: scopes.server_databases,
    };

    let token = ApiKey::generate(KeyKind::Application);
    let key = create!(ApiKey {
        user_id: admin.id,
        kind: KeyKind::Application,
        identifier: token.identifier,
        token_hash: token.token_hash,
        description: input.description.trim(),
        allowed_ips: JsonColumn(allowed_ips),
        scopes: JsonColumn(scopes),
        expires_at: input.expires_at,
    })
    .await?;

    Activity::event("admin:application-key.create", input.request())
        .actor(&admin)
        .property("identifier", &key.identifier)
        .log()
        .await?;

    Ok((
        StatusCode::CREATED,
        Json(CreatedApplicationKey {
            key: ApplicationKeyResource::new(key, &admin),
            token: token.token,
        }),
    ))
}

/// Revoke an application key, whoever made it.
#[utoipa::path(
    delete,
    path = "/api/v1/admin/application-keys/{identifier}", operation_id = "deleteApplicationKey",
    tag = "admin",
    params(("identifier" = String, Path)),
    responses((status = 204), (status = 404))
)]
pub async fn destroy(
    Authenticated(admin): Authenticated<User>,
    Params(identifier): Params<String>,
    request: Request,
) -> laravel::Result<NoContent> {
    let key = ApiKey::query()
        .filter(ApiKey::identifier.eq(&identifier) & ApiKey::kind.eq(KeyKind::Application))
        .first_or_fail()
        .await?;
    ApiKey::query().filter(ApiKey::id.eq(key.id)).delete().await?;

    Activity::event("admin:application-key.delete", &request)
        .actor(&admin)
        .property("identifier", &key.identifier)
        .log()
        .await?;

    Ok(NoContent)
}
