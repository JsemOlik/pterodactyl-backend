//! Emails the panel sends.

use laravel::auth::{Passwords, ResetPasswordEmail};
use laravel::mail::{self as framework, Address, Mailable, Message, Recipients};
use laravel::view::{data, view};

use crate::config::frontend::frontend_url;
use crate::models::User;
use crate::settings::Settings;

/// The panel's current name and email logo. Mail views render outside the request, so these, which may differ from
/// `APP_NAME` and `MAIL_LOGO_URL`, have to be handed to each one, as `app_name` and `mail_logo`.
pub struct Brand {
    pub app_name: String,
    pub mail_logo: Option<String>,
}

/// An email the panel sends.
pub trait PanelMail: Send + Sync + 'static {
    fn message(&self, brand: &Brand) -> laravel::Result<Message>;
}

/// A [`PanelMail`] as it's sent: with the panel's branding, and from the sender in its mail settings.
pub struct Branded<M> {
    pub mail: M,
    brand: Brand,
    from: Address,
}

impl<M: PanelMail> Mailable for Branded<M> {
    fn build(&self) -> laravel::Result<Message> {
        Ok(self.mail.message(&self.brand)?.from(self.from.clone()))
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
        brand: Brand {
            app_name: settings.name(),
            mail_logo: settings.mail_logo(),
        },
        from: settings.from(),
    })
}

/// The framework's password reset email, with the panel's name.
impl PanelMail for ResetPasswordEmail {
    fn message(&self, brand: &Brand) -> laravel::Result<Message> {
        let (app_name, mail_logo) = (&brand.app_name, &brand.mail_logo);
        // Matches the framework's own reset link lifetime.
        let minutes = 60;
        Ok(Message::new().subject("Reset your password").view(view(
            "laravel::auth.reset-password",
            data! { url => self.url, minutes, app_name, mail_logo },
        )))
    }
}

/// Sent when a server owner adds someone who had no account: it lets them choose a password.
pub struct SubuserInvitation {
    pub server: String,
    pub url: String,
}

impl PanelMail for SubuserInvitation {
    fn message(&self, brand: &Brand) -> laravel::Result<Message> {
        let (app_name, mail_logo) = (&brand.app_name, &brand.mail_logo);
        Ok(Message::new()
            .subject(format!("You've been added to {}", self.server))
            .view(view(
                "mail.subuser-invitation",
                data! { server => self.server, url => self.url, app_name, mail_logo },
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
    fn message(&self, brand: &Brand) -> laravel::Result<Message> {
        let (app_name, mail_logo) = (&brand.app_name, &brand.mail_logo);
        Ok(Message::new().subject("Your new account").view(view(
            "mail.account-created",
            data! { username => self.username, url => self.url, choose_password => self.choose_password, app_name, mail_logo },
        )))
    }
}

/// Sent to the admin who asks for it from the mail settings.
pub struct TestEmail {
    pub name: String,
}

impl PanelMail for TestEmail {
    fn message(&self, brand: &Brand) -> laravel::Result<Message> {
        let (app_name, mail_logo) = (&brand.app_name, &brand.mail_logo);
        Ok(Message::new().subject(format!("Test email from {app_name}")).view(view(
            "mail.test-email",
            data! { name => self.name, app_name, mail_logo },
        )))
    }
}

/// Tells someone their account was made: with a link to choose a password, or to sign in with the one they were given.
pub async fn welcome(passwords: &Passwords<User>, user: &User, choose_password: bool) -> laravel::Result<()> {
    let username = user.username.clone();
    if !choose_password {
        let url = frontend_url("/auth/login", &[])?;
        return queue(
            user,
            AccountCreated {
                username,
                url,
                choose_password,
            },
        )
        .await;
    }

    let email = user.email.clone();
    passwords
        .send_reset_link_with(&email, async |user, token| {
            let url = frontend_url(&format!("/password/reset/{token}"), &[("email", &email)])?;

            queue(
                &user,
                AccountCreated {
                    username,
                    url,
                    choose_password,
                },
            )
            .await
        })
        .await?;

    Ok(())
}

/// Sent when something went wrong on a server or a node.
pub struct AlertEmail {
    pub subject: String,
    /// One paragraph each.
    pub lines: Vec<String>,
    pub button: String,
    pub url: String,
    /// Where to turn these emails off.
    pub settings_url: String,
}

impl PanelMail for AlertEmail {
    fn message(&self, brand: &Brand) -> laravel::Result<Message> {
        let (app_name, mail_logo) = (&brand.app_name, &brand.mail_logo);
        Ok(Message::new().subject(self.subject.clone()).view(view(
            "mail.alert",
            data! {
                subject => self.subject,
                lines => self.lines,
                button => self.button,
                url => self.url,
                settings_url => self.settings_url,
                app_name,
                mail_logo
            },
        )))
    }
}
