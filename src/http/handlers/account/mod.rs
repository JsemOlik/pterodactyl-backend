use laravel::auth::Authenticated;
use laravel::prelude::*;
use laravel::str::Uuid;
use laravel::time::Timestamp;
use serde::Serialize;
use utoipa::ToSchema;

use crate::impersonation::Impersonation;
use crate::models::{AdminAccess, AdminPermissions, User};

pub mod activity;
pub mod alerts;
pub mod api_keys;
pub mod email;
pub mod passkeys;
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
    /// What the user may do in the admin area, from their roles. Everything for root admins; none for users without
    /// admin access.
    pub admin: Option<AdminPermissions>,
    pub two_factor_enabled: bool,
    /// Whether the panel requires two-factor authentication of this user. Until it's enabled, only the account
    /// endpoints work.
    pub two_factor_required: bool,
    #[schema(value_type = String, format = DateTime)]
    pub created_at: Timestamp,
    /// Set while an admin is using the panel as this user.
    pub impersonation: Option<ImpersonationResource>,
}

#[derive(Serialize, ToSchema)]
pub struct ImpersonationResource {
    /// The username of the admin.
    pub admin: String,
    /// The impersonated user's ID in the admin area, to go back to their page.
    pub user_id: u64,
}

impl AccountResource {
    pub async fn new(user: &User) -> laravel::Result<Self> {
        let access = AdminAccess::of(user).await?;

        Ok(Self {
            uuid: user.uuid,
            username: user.username.clone(),
            email: user.email.clone(),
            name: user.name.clone(),
            language: user.language.clone(),
            root_admin: user.root_admin,
            admin: access.any().then_some(access.permissions),
            two_factor_enabled: user.has_two_factor(),
            two_factor_required: crate::two_factor::required(user).await?,
            created_at: user.created_at,
            impersonation: None,
        })
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/account", operation_id = "getAccount",
    tag = "account",
    responses((status = 200, body = AccountResource), (status = 401, description = "Not signed in"))
)]
pub async fn show(
    Authenticated(user): Authenticated<User>,
    request: Request,
) -> laravel::Result<Json<AccountResource>> {
    let impersonation = Impersonation::current(&request).map(|current| ImpersonationResource {
        admin: current.admin_username,
        user_id: current.user_id,
    });

    Ok(Json(AccountResource {
        impersonation,
        ..AccountResource::new(&user).await?
    }))
}
