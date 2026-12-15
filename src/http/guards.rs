use laravel::auth::RequestGuard;
use laravel::container::singleton;
use laravel::model::update;
use laravel::prelude::*;
use laravel::time::ToSpan;

use crate::activity::Activity;
use crate::models::{ApiKey, User};

/// Authenticates `Authorization: Bearer ptlc_…` requests with an account API key.
#[singleton]
pub struct ApiKeys;

impl RequestGuard for ApiKeys {
    type User = User;

    async fn user(&self, request: &Request) -> laravel::Result<Option<User>> {
        let Some(token) = request.bearer_token() else {
            return Ok(None);
        };
        let Some(mut key) = ApiKey::find_by_token(token).await? else {
            return Ok(None);
        };
        let Some(user) = User::find(key.user_id).await? else {
            return Ok(None);
        };

        if !key.allows(request.ip()) {
            Activity::event("auth:ip-blocked", request)
                .actor(&user)
                .subject(&user)
                .property("identifier", &key.identifier)
                .log()
                .await?;

            return Err(laravel::abort_with(
                403,
                format!("This API key can't be used from {}.", request.ip()),
            ));
        }

        // Writing on every request would turn reads into writes; a minute's precision is plenty.
        let stale = laravel::now().checked_sub(1.minute())?.timestamp();
        if key.last_used_at.is_none_or(|used| used < stale) {
            update!(key {
                last_used_at: laravel::now()
            })
            .await?;
        }

        Ok(Some(user))
    }
}
