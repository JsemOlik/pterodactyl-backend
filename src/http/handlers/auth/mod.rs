pub mod checkpoint;
pub mod impersonation;
pub mod passkey;
pub mod password;
pub mod session;

use laravel::http::Request;
use laravel::time::ToSpan;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::http::handlers::account::AccountResource;
use crate::models::User;

/// What a sign-in step returns: the account once the user is signed in, or a request for their second factor.
#[derive(Serialize, ToSchema)]
pub struct LoginResult {
    pub two_factor_required: bool,
    /// While two-factor authentication is required: whether the user has a passkey to use instead of a code.
    pub passkey_available: bool,
    pub account: Option<AccountResource>,
}

impl LoginResult {
    pub async fn complete(user: &User) -> laravel::Result<Self> {
        Ok(Self {
            two_factor_required: false,
            passkey_available: false,
            account: Some(AccountResource::new(user).await?),
        })
    }

    pub const fn two_factor_required(passkey_available: bool) -> Self {
        Self {
            two_factor_required: true,
            passkey_available,
            account: None,
        }
    }
}

/// A password check that passed but still waits for the second factor. It lives in the session, not the auth guard,
/// so nothing treats the user as signed in until the checkpoint succeeds.
#[derive(Serialize, Deserialize)]
pub struct PendingLogin {
    pub user_id: u64,
    pub remember: bool,
    pub expires_at: i64,
}

const PENDING_LOGIN: &str = "auth.pending_login";

impl PendingLogin {
    pub fn start(request: &Request, user: &User, remember: bool) -> laravel::Result<()> {
        let expires_at = laravel::now().checked_add(5.minutes())?.timestamp().as_second();
        request.session()?.put(
            PENDING_LOGIN,
            Self {
                user_id: user.id,
                remember,
                expires_at,
            },
        );
        Ok(())
    }

    /// The pending login, if there is one that hasn't expired.
    pub fn current(request: &Request) -> laravel::Result<Option<Self>> {
        let pending: Option<Self> = request.session()?.get(PENDING_LOGIN);
        Ok(pending.filter(|pending| pending.expires_at > laravel::now().timestamp().as_second()))
    }

    pub fn finish(request: &Request) -> laravel::Result<()> {
        request.session()?.forget(PENDING_LOGIN);
        Ok(())
    }
}
