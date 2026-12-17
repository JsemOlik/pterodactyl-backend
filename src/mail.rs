//! Emails the panel sends.

use laravel::mail::Mailable;

/// Sent when a server owner adds someone who had no account: it lets them choose a password.
#[derive(Mailable)]
#[mail(subject = "You've been added to {server}")]
pub struct SubuserInvitation {
    pub server: String,
    pub url: String,
}
