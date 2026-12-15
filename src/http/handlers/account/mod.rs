use laravel::auth::Authenticated;
use laravel::prelude::*;
use laravel::str::Uuid;
use laravel::time::Timestamp;
use serde::Serialize;
use utoipa::ToSchema;

use crate::models::User;

pub mod activity;
pub mod api_keys;
pub mod email;
pub mod password;
pub mod ssh_keys;
pub mod two_factor;

/// The signed-in user, as they see themselves.
#[derive(Serialize, ToSchema)]
pub struct AccountResource {
    pub uuid: Uuid,
    pub username: String,
    pub email: String,
    pub name: String,
    pub language: String,
    pub root_admin: bool,
    pub two_factor_enabled: bool,
    #[schema(value_type = String, format = DateTime)]
    pub created_at: Timestamp,
}

impl From<&User> for AccountResource {
    fn from(user: &User) -> Self {
        Self {
            uuid: user.uuid,
            username: user.username.clone(),
            email: user.email.clone(),
            name: user.name.clone(),
            language: user.language.clone(),
            root_admin: user.root_admin,
            two_factor_enabled: user.has_two_factor(),
            created_at: user.created_at,
        }
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/account", operation_id = "getAccount",
    tag = "account",
    responses((status = 200, body = AccountResource), (status = 401, description = "Not signed in"))
)]
pub async fn show(Authenticated(user): Authenticated<User>) -> Json<AccountResource> {
    Json(AccountResource::from(&user))
}
