use laravel::auth::Authenticated;
use laravel::db::Json as JsonColumn;
use laravel::http::NoContent;
use laravel::model::create;
use laravel::prelude::*;
use laravel::time::Timestamp;
use laravel::validation::{ValidRequest, invalid};
use serde::Serialize;
use utoipa::ToSchema;

use crate::activity::Activity;
use crate::models::{ApiKey, KeyKind, User, parse_range};

/// How many keys one account may hold, as in the old panel.
const LIMIT: u64 = 25;

#[derive(Serialize, ToSchema)]
pub struct ApiKeyResource {
    /// The public part of the key, safe to show. The secret is never returned after creation.
    pub identifier: String,
    pub description: String,
    pub allowed_ips: Vec<String>,
    #[schema(value_type = Option<String>, format = DateTime)]
    pub last_used_at: Option<Timestamp>,
    #[schema(value_type = Option<String>, format = DateTime)]
    pub expires_at: Option<Timestamp>,
    #[schema(value_type = String, format = DateTime)]
    pub created_at: Timestamp,
}

impl From<ApiKey> for ApiKeyResource {
    fn from(key: ApiKey) -> Self {
        Self {
            identifier: key.identifier,
            description: key.description,
            allowed_ips: key.allowed_ips.0,
            last_used_at: key.last_used_at,
            expires_at: key.expires_at,
            created_at: key.created_at,
        }
    }
}

/// The account's API keys.
#[utoipa::path(get, path = "/api/v1/account/api-keys", operation_id = "listApiKeys", tag = "account", responses((status = 200, body = Vec<ApiKeyResource>)))]
pub async fn index(Authenticated(user): Authenticated<User>) -> laravel::Result<Json<Vec<ApiKeyResource>>> {
    let keys = ApiKey::query()
        .filter(ApiKey::user_id.eq(user.id) & ApiKey::kind.eq(KeyKind::Account))
        .order_by(ApiKey::id)
        .get()
        .await?;

    Ok(Json(keys.into_iter().map(ApiKeyResource::from).collect()))
}

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct StoreApiKey {
    #[validate(required, max_length(500))]
    description: String,
    /// IP addresses or CIDR ranges the key may be used from. Leave empty to allow any.
    #[serde(default)]
    #[validate(max_items(50))]
    allowed_ips: Vec<String>,
    /// When the key stops working. Leave out for a key that doesn't expire.
    #[schema(value_type = Option<String>, format = DateTime)]
    expires_at: Option<Timestamp>,
}

#[derive(Serialize, ToSchema)]
pub struct CreatedApiKey {
    pub key: ApiKeyResource,
    /// The full token to send as `Authorization: Bearer …`. Shown once.
    pub token: String,
}

/// Create an API key. The full token is in the response and can't be retrieved again.
#[utoipa::path(
    post,
    path = "/api/v1/account/api-keys", operation_id = "createApiKey",
    tag = "account",
    request_body = StoreApiKey,
    responses(
        (status = 201, body = CreatedApiKey),
        (status = 422, description = "Invalid IP range, a past expiry, or the account already has 25 keys"),
    )
)]
pub async fn store(
    Authenticated(user): Authenticated<User>,
    input: ValidRequest<StoreApiKey>,
) -> laravel::Result<(StatusCode, Json<CreatedApiKey>)> {
    let allowed_ips = allowed_ips(&input.allowed_ips)?;
    check_expiry(input.expires_at)?;
    if ApiKey::query()
        .filter(ApiKey::user_id.eq(user.id) & ApiKey::kind.eq(KeyKind::Account))
        .count()
        .await?
        >= LIMIT
    {
        invalid!(description => format!("An account can have at most {LIMIT} API keys."));
    }

    let token = ApiKey::generate(KeyKind::Account);
    let key = create!(ApiKey {
        user_id: user.id,
        identifier: token.identifier,
        token_hash: token.token_hash,
        description: input.description.trim(),
        allowed_ips: JsonColumn(allowed_ips),
        expires_at: input.expires_at,
    })
    .await?;

    Activity::event("user:api-key.create", input.request())
        .actor(&user)
        .subject(&user)
        .property("identifier", &key.identifier)
        .log()
        .await?;

    Ok((
        StatusCode::CREATED,
        Json(CreatedApiKey {
            key: ApiKeyResource::from(key),
            token: token.token,
        }),
    ))
}

/// The IP addresses and CIDR ranges a key may be used from, normalized, or a validation error naming the bad one.
pub fn allowed_ips(entries: &[String]) -> laravel::Result<Vec<String>> {
    let mut allowed = Vec::with_capacity(entries.len());
    for entry in entries {
        match parse_range(entry) {
            Some(range) => allowed.push(range.to_string()),
            None => invalid!(allowed_ips => format!("\"{entry}\" isn't an IP address or CIDR range.")),
        }
    }

    Ok(allowed)
}

pub fn check_expiry(expires_at: Option<Timestamp>) -> laravel::Result<()> {
    if expires_at.is_some_and(|expires_at| expires_at <= laravel::now().timestamp()) {
        invalid!(expires_at => "The expiry must be in the future.");
    }

    Ok(())
}

/// Revoke an API key.
#[utoipa::path(
    delete,
    path = "/api/v1/account/api-keys/{identifier}", operation_id = "deleteApiKey",
    tag = "account",
    params(("identifier" = String, Path)),
    responses((status = 204), (status = 404))
)]
pub async fn destroy(
    Authenticated(user): Authenticated<User>,
    Params(identifier): Params<String>,
    request: Request,
) -> laravel::Result<NoContent> {
    let key = ApiKey::query()
        .filter(ApiKey::identifier.eq(&identifier) & ApiKey::user_id.eq(user.id) & ApiKey::kind.eq(KeyKind::Account))
        .first_or_fail()
        .await?;
    ApiKey::query().filter(ApiKey::id.eq(key.id)).delete().await?;

    Activity::event("user:api-key.delete", &request)
        .actor(&user)
        .subject(&user)
        .property("identifier", &key.identifier)
        .log()
        .await?;

    Ok(NoContent)
}
