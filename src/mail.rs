//! Emails the panel sends.

use laravel::mail::Mailable;

/// Sent when a server owner adds someone who had no account: it lets them choose a password.
#[derive(Mailable)]
#[mail(subject = "You've been added to {server}")]
pub struct SubuserInvitation {
    pub server: String,
    pub url: String,
}

/// Sent when an account is made for someone through the application API. `url` signs them in, or, for an
/// account made without a password, lets them choose one.
#[derive(Mailable)]
#[mail(subject = "Your new account")]
pub struct AccountCreated {
    pub username: String,
    pub url: String,
    pub choose_password: bool,
}
