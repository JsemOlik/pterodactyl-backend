use laravel::auth::{Auth, Authenticated};
use laravel::http::NoContent;
use laravel::prelude::*;

use crate::activity::Activity;
use crate::impersonation::Impersonation;
use crate::models::User;

/// Stop impersonating, and go back to being the admin.
#[utoipa::path(
    delete,
    path = "/api/v1/auth/impersonation", operation_id = "stopImpersonating",
    tag = "auth",
    responses((status = 204), (status = 409, description = "Not impersonating anyone"))
)]
pub async fn destroy(
    auth: Auth<User>,
    Authenticated(user): Authenticated<User>,
    request: Request,
) -> laravel::Result<NoContent> {
    let Some(impersonation) = Impersonation::current(&request) else {
        return Err(laravel::abort_with(409, "You aren't impersonating anyone."));
    };
    let admin = impersonation.stop(&auth, &request).await?;

    Activity::event("admin:user.impersonate-stop", &request)
        .actor(&admin)
        .subject(&user)
        .log()
        .await?;

    Ok(NoContent)
}
