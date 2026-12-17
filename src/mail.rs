//! Emails the panel sends.

use laravel::auth::ResetPasswordEmail;
use laravel::mail::{self as framework, Address, Mailable, Message, Recipients};
use laravel::view::{data, view};

use crate::settings::Settings;

/// An email the panel sends. Mail views render outside the request, so the panel's current name, which may differ
/// from `APP_NAME`, has to be handed to each one.
pub trait PanelMail: Send + Sync + 'static {
    fn message(&self, app_name: &str) -> laravel::Result<Message>;
}

/// A [`PanelMail`] as it's sent: with the panel's name, and from the sender in its mail settings.
pub struct Branded<M> {
    pub mail: M,
    app_name: String,
    from: Address,
}

impl<M: PanelMail> Mailable for Branded<M> {
    fn build(&self) -> laravel::Result<Message> {
        Ok(self.mail.message(&self.app_name)?.from(self.from.clone()))
    }
}

/// Queue an email, as [`Branded`].
pub async fn queue<M: PanelMail>(to: impl Recipients, mail: M) -> laravel::Result<()> {
    framework::to(to).queue(branded(mail).await?).await
}

/// Send an email now, as [`Branded`], so a mail server's error reaches the caller.
pub async fn send<M: PanelMail>(to: impl Recipients, mail: M) -> laravel::Result<()> {
    framework::to(to).send(branded(mail).await?).await?;
    Ok(())
}

async fn branded<M: PanelMail>(mail: M) -> laravel::Result<Branded<M>> {
    let settings = Settings::load().await?;

    Ok(Branded {
        mail,
        app_name: settings.name(),
        from: settings.from(),
    })
}

/// The framework's password reset email, with the panel's name.
impl PanelMail for ResetPasswordEmail {
    fn message(&self, app_name: &str) -> laravel::Result<Message> {
        // Matches the framework's own reset link lifetime.
        let minutes = 60;
        Ok(Message::new().subject("Reset your password").view(view(
            "laravel::auth.reset-password",
            data! { url => self.url, minutes, app_name },
        )))
    }
}

/// Sent when a server owner adds someone who had no account: it lets them choose a password.
pub struct SubuserInvitation {
    pub server: String,
    pub url: String,
}

impl PanelMail for SubuserInvitation {
    fn message(&self, app_name: &str) -> laravel::Result<Message> {
        Ok(Message::new()
            .subject(format!("You've been added to {}", self.server))
            .view(view(
                "mail.subuser-invitation",
                data! { server => self.server, url => self.url, app_name },
            )))
    }
}

/// Sent when an account is made for someone through the application API. `url` signs them in, or, for an
/// account made without a password, lets them choose one.
pub struct AccountCreated {
    pub username: String,
    pub url: String,
    pub choose_password: bool,
}

impl PanelMail for AccountCreated {
    fn message(&self, app_name: &str) -> laravel::Result<Message> {
        Ok(Message::new().subject("Your new account").view(view(
            "mail.account-created",
            data! { username => self.username, url => self.url, choose_password => self.choose_password, app_name },
        )))
    }
}

/// Sent to the admin who asks for it from the mail settings.
pub struct TestEmail {
    pub name: String,
}

impl PanelMail for TestEmail {
    fn message(&self, app_name: &str) -> laravel::Result<Message> {
        Ok(Message::new()
            .subject(format!("Test email from {app_name}"))
            .view(view("mail.test-email", data! { name => self.name, app_name })))
    }
}
