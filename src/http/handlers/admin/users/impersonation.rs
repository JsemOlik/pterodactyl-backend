use laravel::auth::{Auth, Authenticated};
use laravel::http::NoContent;
use laravel::prelude::*;

use crate::activity::Activity;
use crate::impersonation::Impersonation;
use crate::models::User;

/// Use the panel as this user, until `/api/v1/auth/impersonation` is deleted. Root admins only.
#[utoipa::path(
    post,
    path = "/api/v1/admin/users/{user}/impersonation", operation_id = "impersonateUser",
    tag = "admin",
    params(("user" = u64, Path)),
    responses(
        (status = 204),
        (status = 404),
        (status = 409, description = "It's your own account, or you're already impersonating someone"),
    )
)]
pub async fn store(
    auth: Auth<User>,
    Authenticated(admin): Authenticated<User>,
    user: User,
    request: Request,
) -> laravel::Result<NoContent> {
    if Impersonation::current(&request).is_some() {
        return Err(laravel::abort_with(
            409,
            "You're already impersonating someone. Stop that first.",
        ));
    }
    if user.id == admin.id {
        return Err(laravel::abort_with(409, "You can't impersonate yourself."));
    }

    Activity::event("admin:user.impersonate", &request)
        .actor(&admin)
        .subject(&user)
        .log()
        .await?;
    Impersonation::start(&auth, &request, &admin, &user).await?;

    Ok(NoContent)
}
