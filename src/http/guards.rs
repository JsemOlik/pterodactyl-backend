use laravel::auth::RequestGuard;
use laravel::container::singleton;
use laravel::model::update;
use laravel::prelude::*;
use laravel::time::ToSpan;

use crate::activity::Activity;
use sha2::{Digest, Sha256};

use crate::models::{ApiKey, DeployKey, Node, User};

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

/// Authenticates Wings, which sends `Authorization: Bearer <token_id>.<token>` with its node's credentials.
#[singleton]
pub struct NodeTokens;

impl RequestGuard for NodeTokens {
    type User = Node;

    async fn user(&self, request: &Request) -> laravel::Result<Option<Node>> {
        let Some(bearer) = request.bearer_token() else {
            return Ok(None);
        };
        let Some((token_id, token)) = bearer
            .split_once('.')
            .filter(|(id, token)| !id.is_empty() && !token.is_empty())
        else {
            return Err(laravel::abort_with(
                400,
                "The Authorization header isn't in the token_id.token format.",
            ));
        };

        let node = Node::first_where(Node::daemon_token_id.eq(token_id)).await?;
        // Comparing digests keeps the time taken from depending on how much of the token matched.
        match node {
            Some(node) if Sha256::digest(node.daemon_token.as_bytes()) == Sha256::digest(token.as_bytes()) => {
                Ok(Some(node))
            }
            _ => Err(laravel::abort_with(403, "The node token isn't valid.")),
        }
    }
}

/// Authenticates `wings configure` with a deploy key, as the node the key was made for.
#[singleton]
pub struct DeployKeys;

impl RequestGuard for DeployKeys {
    type User = Node;

    async fn user(&self, request: &Request) -> laravel::Result<Option<Node>> {
        let Some(token) = request.bearer_token() else {
            return Ok(None);
        };
        let Some(key) = DeployKey::find_by_token(token).await? else {
            return Err(laravel::abort_with(403, "The deploy key isn't valid or has expired."));
        };

        Node::find(key.node_id).await
    }
}
