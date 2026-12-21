//! Panel settings admins change from the admin area, kept in the `settings` table. Anything left unset falls back
//! to `.env`, so a panel that never saves a setting behaves as configured there.

use laravel::cache;
use laravel::mail::Address;
use laravel::model::create;
use laravel::prelude::*;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::models::Setting;
use crate::smtp::SmtpConfig;

const CACHE_KEY: &str = "panel-settings";

/// A look for the panel. `System` follows the device's light or dark setting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Enum, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    Light,
    Dark,
    Classic,
    #[default]
    System,
}

/// Who must have two-factor authentication before they can use the panel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Enum, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TwoFactorPolicy {
    /// Nobody; it's up to each user.
    #[default]
    Optional,
    /// Root admins, and anyone whose roles give them admin access.
    Admins,
    Everyone,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Security {
    pub two_factor: TwoFactorPolicy,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct General {
    /// Shown in the browser tab, emails and authenticator apps. `APP_NAME` when unset.
    pub name: Option<String>,
    /// The theme for browsers where nobody picked one. Users can still choose their own.
    pub default_theme: Option<Theme>,
}

/// How the `smtp` mailer reaches its server, and who emails are from.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Mail {
    pub host: Option<String>,
    pub port: Option<u16>,
    /// `tls`, `starttls` or `none`.
    pub encryption: Option<String>,
    pub username: Option<String>,
    /// Encrypted with the app key.
    pub password: Option<String>,
    pub from_address: Option<String>,
    pub from_name: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Branding {
    /// The logo's file name under [`LOGO_DIRECTORY`] on the default storage disk, like `<sha256 prefix>.png`.
    pub logo: Option<String>,
}

/// Where uploaded logos are kept on the default storage disk.
pub const LOGO_DIRECTORY: &str = "branding";

/// Keys for other services.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Integrations {
    /// Encrypted with the app key.
    pub curseforge_key: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Settings {
    pub general: General,
    #[serde(default)]
    pub branding: Branding,
    #[serde(default)]
    pub security: Security,
    #[serde(default)]
    pub integrations: Integrations,
    /// Saved only once an admin changes the mail settings, so `.env` stays in charge until then.
    pub mail: Option<Mail>,
}

impl Settings {
    /// The current settings. They're cached, and every process sees a change as soon as it's saved.
    pub async fn load() -> laravel::Result<Self> {
        cache::remember(CACHE_KEY, 1.hour(), async || {
            Ok(Self {
                general: group("general").await?.unwrap_or_default(),
                branding: group("branding").await?.unwrap_or_default(),
                security: group("security").await?.unwrap_or_default(),
                integrations: group("integrations").await?.unwrap_or_default(),
                mail: group("mail").await?,
            })
        })
        .await
    }

    pub async fn save_general(general: &General) -> laravel::Result<()> {
        save("general", general).await
    }

    pub async fn save_mail(mail: &Mail) -> laravel::Result<()> {
        save("mail", mail).await
    }

    pub async fn save_branding(branding: &Branding) -> laravel::Result<()> {
        save("branding", branding).await
    }

    pub async fn save_security(security: &Security) -> laravel::Result<()> {
        save("security", security).await
    }

    pub async fn save_integrations(integrations: &Integrations) -> laravel::Result<()> {
        save("integrations", integrations).await
    }

    /// Where browsers load the logo from.
    pub fn logo_url(&self) -> Option<String> {
        let logo = self.branding.logo.as_ref()?;
        let base = laravel::config().app.url.trim_end_matches('/').to_owned();

        Some(format!("{base}/api/v1/branding/{logo}"))
    }

    /// The logo for email headers: the uploaded one when mail clients can show it, or `MAIL_LOGO_URL`.
    pub fn mail_logo(&self) -> Option<String> {
        let shows_in_mail = self
            .branding
            .logo
            .as_deref()
            .is_some_and(|logo| [".png", ".jpg", ".gif"].iter().any(|ext| logo.ends_with(ext)));
        if shows_in_mail {
            return self.logo_url();
        }

        laravel::config().mail.logo.clone()
    }

    pub fn default_theme(&self) -> Theme {
        self.general.default_theme.unwrap_or_default()
    }

    pub fn name(&self) -> String {
        self.general
            .name
            .clone()
            .unwrap_or_else(|| laravel::config().app.name.clone())
    }

    /// The SMTP server to send through: the saved settings, or `.env`'s.
    pub fn smtp(&self) -> laravel::Result<SmtpConfig> {
        let env = laravel::config().section::<SmtpConfig>().clone();
        let Some(mail) = &self.mail else {
            return Ok(env);
        };

        Ok(SmtpConfig {
            host: mail.host.clone(),
            port: mail.port,
            username: mail.username.clone(),
            password: mail
                .password
                .as_deref()
                .map(laravel::crypt::decrypt_string)
                .transpose()?,
            encryption: mail.encryption.clone(),
        })
    }

    /// Who emails are from.
    pub fn from(&self) -> Address {
        let default = &laravel::config().mail.from;
        let saved = self.mail.as_ref();
        let email = saved
            .and_then(|mail| mail.from_address.clone())
            .unwrap_or_else(|| default.email().to_owned());
        // A sender named after `APP_NAME`, as `.env.example` sets it, follows the panel's name when it's renamed.
        let name = saved
            .and_then(|mail| mail.from_name.clone())
            .or_else(|| {
                default
                    .name()
                    .filter(|name| *name != laravel::config().app.name)
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| self.name());

        Address::new(email).with_name(name)
    }
}

async fn group<T: DeserializeOwned>(key: &str) -> laravel::Result<Option<T>> {
    let Some(row) = Setting::first_where(Setting::key.eq(key)).await? else {
        return Ok(None);
    };

    Ok(Some(serde_json::from_value(row.value.0)?))
}

async fn save(key: &str, value: &impl Serialize) -> laravel::Result<()> {
    let value = laravel::db::Json(serde_json::to_value(value)?);
    match Setting::first_where(Setting::key.eq(key)).await? {
        Some(row) => {
            Setting::query()
                .filter(Setting::id.eq(row.id))
                .update()
                .value(value)
                .await?;
        }
        None => {
            create!(Setting { key: key, value: value }).await?;
        }
    }
    cache::forget(CACHE_KEY).await?;

    Ok(())
}
