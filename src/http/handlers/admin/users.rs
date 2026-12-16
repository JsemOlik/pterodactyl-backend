use laravel::pagination::Paginator;
use laravel::prelude::*;
use laravel::str::Uuid;
use laravel::time::Timestamp;
use serde::Serialize;
use utoipa::ToSchema;

use crate::models::User;
use crate::openapi::Page;

/// A user, as admins see them in lists and pickers.
#[derive(Serialize, ToSchema)]
pub struct UserSummary {
    pub id: u64,
    #[schema(value_type = String, format = Uuid)]
    pub uuid: Uuid,
    pub username: String,
    pub email: String,
    pub name: String,
    pub root_admin: bool,
    pub two_factor_enabled: bool,
    #[schema(value_type = String, format = DateTime)]
    pub created_at: Timestamp,
}

impl From<User> for UserSummary {
    fn from(user: User) -> Self {
        Self {
            two_factor_enabled: user.has_two_factor(),
            id: user.id,
            uuid: user.uuid,
            username: user.username,
            email: user.email,
            name: user.name,
            root_admin: user.root_admin,
            created_at: user.created_at,
        }
    }
}

#[laravel::query]
pub struct UserFilters {
    /// Matches the username, email, or name.
    search: Option<String>,
    #[default = 50]
    #[validate(min_value(1), max_value(100))]
    per_page: u64,
}

#[utoipa::path(
    get,
    path = "/api/v1/admin/users", operation_id = "listUsers",
    tag = "admin",
    params(
        ("search" = Option<String>, Query, description = "Matches the username, email, or name"),
        ("page" = Option<u64>, Query, description = "Page number, from 1"),
        ("per_page" = Option<u64>, Query, description = "Users per page, 1 to 100 (default 50)"),
    ),
    responses((status = 200, body = Page<UserSummary>))
)]
pub async fn index(Query(filters): Query<UserFilters>) -> laravel::Result<Json<Paginator<UserSummary>>> {
    let search = filters
        .search
        .as_deref()
        .map(str::trim)
        .filter(|search| !search.is_empty());

    let users = User::query()
        .when_some(search, |query, search| {
            query.filter(User::username.contains(search) | User::email.contains(search) | User::name.contains(search))
        })
        .order_by(User::username)
        .paginate(filters.per_page)
        .await?
        .map(UserSummary::from);

    Ok(Json(users))
}
