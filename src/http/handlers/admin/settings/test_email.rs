use laravel::auth::Authenticated;
use laravel::http::NoContent;

use crate::mail::{self, TestEmail};
use crate::models::User;

/// Send a test email to the signed-in admin, through the saved mail settings.
#[utoipa::path(
    post,
    path = "/api/v1/admin/settings/mail/test", operation_id = "sendTestEmail",
    tag = "admin",
    responses((status = 204), (status = 502, description = "The mail server couldn't be reached or refused the email"))
)]
pub async fn store(Authenticated(admin): Authenticated<User>) -> laravel::Result<NoContent> {
    let name = if admin.name.is_empty() {
        admin.username.clone()
    } else {
        admin.name.clone()
    };
    mail::send(&admin, TestEmail { name })
        .await
        .map_err(|error| laravel::abort_with(502, format!("The email couldn't be sent: {error}")))?;

    Ok(NoContent)
}
