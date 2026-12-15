use laravel::auth::Authenticated;
use laravel::http::NoContent;
use laravel::model::create;
use laravel::prelude::*;
use laravel::time::Timestamp;
use laravel::validation::{ValidRequest, invalid};
use serde::Serialize;
use utoipa::ToSchema;

use crate::activity::Activity;
use crate::models::{SshKey, User};

#[derive(Serialize, ToSchema)]
pub struct SshKeyResource {
    pub id: u64,
    pub name: String,
    /// The SHA256 fingerprint, as `ssh-keygen -lf` prints it.
    pub fingerprint: String,
    pub public_key: String,
    #[schema(value_type = String, format = DateTime)]
    pub created_at: Timestamp,
}

impl From<SshKey> for SshKeyResource {
    fn from(key: SshKey) -> Self {
        Self {
            id: key.id,
            name: key.name,
            fingerprint: format!("SHA256:{}", key.fingerprint),
            public_key: key.public_key,
            created_at: key.created_at,
        }
    }
}

/// The account's SSH keys for SFTP.
#[utoipa::path(get, path = "/api/v1/account/ssh-keys", operation_id = "listSshKeys", tag = "account", responses((status = 200, body = Vec<SshKeyResource>)))]
pub async fn index(Authenticated(user): Authenticated<User>) -> laravel::Result<Json<Vec<SshKeyResource>>> {
    let keys = SshKey::query()
        .filter(SshKey::user_id.eq(user.id))
        .order_by(SshKey::id)
        .get()
        .await?;

    Ok(Json(keys.into_iter().map(SshKeyResource::from).collect()))
}

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct StoreSshKey {
    #[validate(required, max_length(191))]
    name: String,
    /// In OpenSSH form, like the contents of `~/.ssh/id_ed25519.pub`.
    #[validate(required, max_length(16384))]
    public_key: String,
}

/// Add an SSH key. RSA keys need at least 2048 bits; DSA keys are refused.
#[utoipa::path(
    post,
    path = "/api/v1/account/ssh-keys", operation_id = "createSshKey",
    tag = "account",
    request_body = StoreSshKey,
    responses((status = 201, body = SshKeyResource), (status = 422, description = "Invalid, unsupported or duplicate key"))
)]
pub async fn store(
    Authenticated(user): Authenticated<User>,
    input: ValidRequest<StoreSshKey>,
) -> laravel::Result<(StatusCode, Json<SshKeyResource>)> {
    let parsed = match SshKey::parse(&input.public_key) {
        Ok(parsed) => parsed,
        Err(message) => invalid!(public_key => message),
    };

    let duplicate = SshKey::query()
        .filter(SshKey::user_id.eq(user.id) & SshKey::fingerprint.eq(&parsed.fingerprint))
        .exists()
        .await?;
    if duplicate {
        invalid!(public_key => "That key is already on your account.");
    }

    let key = create!(SshKey {
        user_id: user.id,
        name: input.name.trim(),
        fingerprint: parsed.fingerprint,
        public_key: parsed.public_key,
    })
    .await?;

    Activity::event("user:ssh-key.create", input.request())
        .actor(&user)
        .subject(&user)
        .property("name", &key.name)
        .property("fingerprint", &key.fingerprint)
        .log()
        .await?;

    Ok((StatusCode::CREATED, Json(SshKeyResource::from(key))))
}

/// Remove an SSH key.
#[utoipa::path(
    delete,
    path = "/api/v1/account/ssh-keys/{id}", operation_id = "deleteSshKey",
    tag = "account",
    params(("id" = u64, Path)),
    responses((status = 204), (status = 404))
)]
pub async fn destroy(
    Authenticated(user): Authenticated<User>,
    Params(id): Params<u64>,
    request: Request,
) -> laravel::Result<NoContent> {
    let key = SshKey::query()
        .filter(SshKey::id.eq(id) & SshKey::user_id.eq(user.id))
        .first_or_fail()
        .await?;
    SshKey::query().filter(SshKey::id.eq(key.id)).delete().await?;

    Activity::event("user:ssh-key.delete", &request)
        .actor(&user)
        .subject(&user)
        .property("name", &key.name)
        .property("fingerprint", &key.fingerprint)
        .log()
        .await?;

    Ok(NoContent)
}
