//! Lets a root admin use the panel as another user. The session is signed in as that user, so every check sees them
//! and nobody else, and also remembers which admin it belongs to.

use laravel::auth::Auth;
use laravel::prelude::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::models::User;

const KEY: &str = "auth.impersonation";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Impersonation {
    /// Who the session is signed in as.
    pub user_id: u64,
    pub admin_id: u64,
    pub admin_username: String,
    /// Changes with the admin's password, which has to end this session like their others.
    fingerprint: String,
}

impl Impersonation {
    /// The impersonation going on in the request's session, if any. API-key requests have no session.
    pub fn current(request: &Request) -> Option<Self> {
        request.session().ok()?.get(KEY)
    }

    pub async fn start(auth: &Auth<User>, request: &Request, admin: &User, user: &User) -> laravel::Result<()> {
        auth.login(user).await?;
        request.session()?.put(
            KEY,
            Self {
                user_id: user.id,
                admin_id: admin.id,
                admin_username: admin.username.clone(),
                fingerprint: fingerprint(admin),
            },
        );

        Ok(())
    }

    /// Signs the session back in as the admin.
    pub async fn stop(&self, auth: &Auth<User>, request: &Request) -> laravel::Result<User> {
        let Some(admin) = self.admin().await? else {
            request.session()?.invalidate()?;
            return Err(laravel::abort(401));
        };
        request.session()?.forget(KEY);
        auth.login(&admin).await?;

        Ok(admin)
    }

    /// The admin, as long as they may still impersonate: they exist, are a root admin, and have the same password.
    pub async fn admin(&self) -> laravel::Result<Option<User>> {
        Ok(User::find(self.admin_id)
            .await?
            .filter(|admin| admin.root_admin && fingerprint(admin) == self.fingerprint))
    }

    /// For a session that has since signed in as someone else.
    pub fn forget(request: &Request) -> laravel::Result<()> {
        request.session()?.forget(KEY);
        Ok(())
    }
}

fn fingerprint(admin: &User) -> String {
    Sha256::digest(admin.password.as_str().as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
