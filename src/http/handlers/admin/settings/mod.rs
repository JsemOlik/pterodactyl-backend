//! Panel-wide settings: the panel's name, who needs two-factor authentication, and how it sends email.

pub mod general;
pub mod integrations;
pub mod logo;
pub mod mail;
pub mod security;
pub mod test_email;

use laravel::prelude::*;
use serde::Serialize;
use utoipa::ToSchema;

use crate::settings::{Settings, Theme, TwoFactorPolicy};
use crate::smtp::SmtpConfig;

#[derive(Serialize, ToSchema)]
pub struct SettingsResource {
    pub general: GeneralResource,
    pub branding: BrandingResource,
    pub security: SecurityResource,
    pub integrations: IntegrationsResource,
    pub mail: MailResource,
}

#[derive(Serialize, ToSchema)]
pub struct GeneralResource {
    /// Shown in the browser tab, emails and authenticator apps.
    pub name: String,
    /// The theme for browsers where nobody picked one.
    pub default_theme: Theme,
}

#[derive(Serialize, ToSchema)]
pub struct BrandingResource {
    /// The uploaded logo, or none for the default mark.
    pub logo_url: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct SecurityResource {
    /// Who must have two-factor authentication before they can use the panel.
    pub two_factor: TwoFactorPolicy,
}

#[derive(Serialize, ToSchema)]
pub struct IntegrationsResource {
    /// Whether a CurseForge API key is saved. The key itself is never returned.
    pub has_curseforge_key: bool,
}

/// What the panel sends email with. The values are the saved settings, or `.env`'s until they're saved.
#[derive(Serialize, ToSchema)]
pub struct MailResource {
    /// `MAIL_MAILER`. The SMTP settings below can only be changed when it's `smtp`.
    pub mailer: String,
    pub editable: bool,
    pub host: Option<String>,
    pub port: Option<u16>,
    /// `tls`, `starttls` or `none`.
    pub encryption: String,
    pub username: Option<String>,
    /// Whether a password is set. The password itself is never returned.
    pub has_password: bool,
    pub from_address: String,
    pub from_name: String,
}

impl SettingsResource {
    pub fn new(settings: &Settings) -> laravel::Result<Self> {
        let smtp = settings.smtp()?;
        let from = settings.from();
        let mailer = laravel::config().mail.default.clone();

        Ok(Self {
            general: GeneralResource {
                name: settings.name(),
                default_theme: settings.default_theme(),
            },
            branding: BrandingResource {
                logo_url: settings.logo_url(),
            },
            security: SecurityResource {
                two_factor: settings.security.two_factor,
            },
            integrations: IntegrationsResource {
                has_curseforge_key: settings.integrations.curseforge_key.is_some(),
            },
            mail: MailResource {
                editable: mailer == "smtp",
                mailer,
                encryption: encryption_name(&smtp).to_owned(),
                host: smtp.host,
                port: smtp.port,
                username: smtp.username.filter(|username| !username.is_empty()),
                has_password: smtp.password.is_some_and(|password| !password.is_empty()),
                from_address: from.email().to_owned(),
                from_name: from.name().unwrap_or_default().to_owned(),
            },
        })
    }
}

fn encryption_name(smtp: &SmtpConfig) -> &'static str {
    match smtp.encryption() {
        crate::smtp::Encryption::Tls => "tls",
        crate::smtp::Encryption::StartTls => "starttls",
        crate::smtp::Encryption::None => "none",
    }
}

/// The panel's settings.
#[utoipa::path(
    get,
    path = "/api/v1/admin/settings", operation_id = "getSettings",
    tag = "admin",
    responses((status = 200, body = SettingsResource))
)]
pub async fn show() -> laravel::Result<Json<SettingsResource>> {
    Ok(Json(SettingsResource::new(&Settings::load().await?)?))
}
