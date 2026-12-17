//! An SMTP mail transport. Laravel for Rust only ships API-based mailers, but a self-hosted panel mostly talks to
//! a plain SMTP server.

use laravel::config::Section;
use laravel::mail::{Email, SentMessage, Transport};
use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::client::{Tls, TlsParameters};
use lettre::{Address, AsyncSmtpTransport, AsyncTransport, Tokio1Executor, address::Envelope};

use crate::settings::Settings;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encryption {
    /// TLS from the first byte, usually on port 465.
    Tls,
    /// Upgrade a plain connection with STARTTLS, usually on port 587.
    StartTls,
    /// No encryption. Only for local relays and test servers like Mailpit.
    None,
}

#[derive(Debug, Clone, Section)]
pub struct SmtpConfig {
    #[env("MAIL_HOST")]
    pub host: Option<String>,
    #[env("MAIL_PORT")]
    pub port: Option<u16>,
    #[env("MAIL_USERNAME")]
    pub username: Option<String>,
    #[env("MAIL_PASSWORD")]
    pub password: Option<String>,
    #[env("MAIL_ENCRYPTION")]
    pub encryption: Option<String>,
}

impl SmtpConfig {
    pub fn encryption(&self) -> Encryption {
        match self.encryption.as_deref().map(str::to_ascii_lowercase).as_deref() {
            Some("tls" | "ssl" | "smtps") => Encryption::Tls,
            Some("none" | "" | "null") => Encryption::None,
            _ => Encryption::StartTls,
        }
    }
}

/// Sends through the SMTP server in the panel's mail settings, read on every send so a change applies at once.
pub struct SmtpTransport;

impl SmtpTransport {
    fn mailer(config: &SmtpConfig) -> laravel::Result<AsyncSmtpTransport<Tokio1Executor>> {
        let host = config.host.clone().unwrap_or_else(|| "127.0.0.1".to_owned());
        let encryption = config.encryption();
        let port = config.port.unwrap_or(match encryption {
            Encryption::Tls => 465,
            Encryption::StartTls => 587,
            Encryption::None => 25,
        });

        let tls = match encryption {
            Encryption::Tls => Tls::Wrapper(TlsParameters::new(host.clone())?),
            Encryption::StartTls => Tls::Required(TlsParameters::new(host.clone())?),
            Encryption::None => Tls::None,
        };

        let mut builder = AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&host)
            .port(port)
            .tls(tls);
        let username = config.username.as_deref().filter(|username| !username.is_empty());
        if let Some(username) = username {
            let password = config.password.clone().unwrap_or_default();
            builder = builder.credentials(Credentials::new(username.to_owned(), password));
        }

        Ok(builder.build())
    }
}

impl Transport for SmtpTransport {
    async fn send(&self, email: &Email) -> laravel::Result<SentMessage> {
        let from: Address = email.from().email().parse()?;
        let recipients = email
            .to()
            .iter()
            .chain(email.cc())
            .chain(email.bcc())
            .map(|address| address.email().parse::<Address>())
            .collect::<Result<Vec<_>, _>>()?;

        let envelope = Envelope::new(Some(from), recipients)?;
        let mailer = Self::mailer(&Settings::load().await?.smtp()?)?;
        let response = mailer.send_raw(&envelope, &email.to_mime().await?).await?;

        Ok(SentMessage::new(response.message().collect::<Vec<_>>().join(" ")))
    }
}
