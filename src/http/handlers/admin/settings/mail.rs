use laravel::auth::Authenticated;
use laravel::prelude::*;
use laravel::validation::{Sometimes, ValidRequest};
use utoipa::ToSchema;

use super::SettingsResource;
use crate::activity::Activity;
use crate::models::User;
use crate::settings::{Mail, Settings};

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct UpdateMail {
    #[validate(required, max_length(191))]
    host: String,
    #[validate(required, min_value(1), max_value(65535))]
    port: u16,
    /// `tls` (usually port 465), `starttls` (587) or `none` (only for local relays).
    #[validate(required, one_of("tls", "starttls", "none"))]
    encryption: String,
    #[validate(max_length(191))]
    username: Option<String>,
    /// Left out, the saved password is kept. Empty or `null` removes it.
    #[schema(value_type = Option<String>)]
    password: Sometimes<Option<String>>,
    #[validate(required, email, max_length(191))]
    from_address: String,
    #[validate(required, max_length(191))]
    from_name: String,
}

/// Change the SMTP server the panel sends email through, and who it's from. Only when `MAIL_MAILER` is `smtp`.
#[utoipa::path(
    put,
    path = "/api/v1/admin/settings/mail", operation_id = "updateMailSettings",
    tag = "admin",
    request_body = UpdateMail,
    responses(
        (status = 200, body = SettingsResource),
        (status = 409, description = "The panel doesn't send email over SMTP"),
        (status = 422),
    )
)]
pub async fn update(
    Authenticated(admin): Authenticated<User>,
    input: ValidRequest<UpdateMail>,
) -> laravel::Result<Json<SettingsResource>> {
    if laravel::config().mail.default != "smtp" {
        return Err(laravel::abort_with(
            409,
            "Mail settings can only be changed when the panel sends email over SMTP (MAIL_MAILER=smtp).",
        ));
    }

    let settings = Settings::load().await?;
    let password = match input.password.present() {
        Some(password) => password
            .as_deref()
            .filter(|password| !password.is_empty())
            .map(laravel::crypt::encrypt_string)
            .transpose()?,
        None => match &settings.mail {
            Some(mail) => mail.password.clone(),
            None => settings
                .smtp()?
                .password
                .filter(|password| !password.is_empty())
                .as_deref()
                .map(laravel::crypt::encrypt_string)
                .transpose()?,
        },
    };
    Settings::save_mail(&Mail {
        host: Some(input.host.trim().to_owned()),
        port: Some(input.port),
        encryption: Some(input.encryption.clone()),
        username: input
            .username
            .as_deref()
            .map(str::trim)
            .filter(|username| !username.is_empty())
            .map(str::to_owned),
        password,
        from_address: Some(input.from_address.trim().to_owned()),
        from_name: Some(input.from_name.trim().to_owned()),
    })
    .await?;

    Activity::event("admin:settings.mail", input.request())
        .actor(&admin)
        .log()
        .await?;

    Ok(Json(SettingsResource::new(&Settings::load().await?)?))
}
