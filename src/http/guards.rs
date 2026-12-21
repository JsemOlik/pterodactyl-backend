use laravel::auth::RequestGuard;
use laravel::container::singleton;
use laravel::model::update;
use laravel::prelude::*;
use laravel::time::ToSpan;
use sha2::{Digest, Sha256};

use crate::activity::Activity;
use crate::http::fractal::errors::api_error;
use crate::models::{Access, ApiKey, DeployKey, KeyKind, Node, Resource, Scopes, User};
use crate::two_factor;

/// Authenticates `Authorization: Bearer ptlc_…` requests with an account API key.
#[singleton]
pub struct ApiKeys;

impl RequestGuard for ApiKeys {
    type User = User;

    async fn user(&self, request: &Request) -> laravel::Result<Option<User>> {
        let Some(token) = request.bearer_token() else {
            return Ok(None);
        };
        match ApiKey::find_by_token(token).await? {
            Some(key) if key.kind == KeyKind::Account => Ok(use_key(key, request).await?.map(|caller| caller.user)),
            _ => Ok(None),
        }
    }
}

/// Authenticates `/api/application` with an application key (`ptla_…`), or a root admin's account key, which
/// may do everything there as it did in the old panel.
#[singleton]
pub struct ApplicationKeys;

/// Who is calling `/api/application`, and what their key lets them do.
#[derive(Clone)]
pub struct ApplicationCaller {
    pub user: User,
    pub key: ApiKey,
}

impl ApplicationCaller {
    pub fn can(&self, resource: Resource, access: Access) -> bool {
        match self.key.kind {
            KeyKind::Account => true,
            KeyKind::Application => self.key.scopes.allows(resource, access),
        }
    }

    /// Whether the key may make or change root admins: only one that may change everything, as in the old panel.
    pub fn can_manage_administrators(&self) -> bool {
        Resource::ALL.iter().all(|resource| self.can(*resource, Access::Write))
    }

    pub fn scopes(&self) -> Scopes {
        match self.key.kind {
            KeyKind::Account => Scopes::full(),
            KeyKind::Application => self.key.scopes.0.clone(),
        }
    }

    /// Fails with the old panel's 403 unless the key reaches this far.
    pub fn authorize(&self, resource: Resource, access: Access) -> laravel::Result<()> {
        if self.can(resource, access) {
            Ok(())
        } else {
            Err(laravel::abort_with(403, "This action is unauthorized."))
        }
    }
}

impl laravel::auth::Authenticatable for ApplicationCaller {
    type Id = u64;

    fn auth_id(&self) -> u64 {
        self.key.id
    }

    fn auth_password(&self) -> Option<&laravel::hash::PasswordHash> {
        None
    }

    fn remember_token(&self) -> Option<&str> {
        None
    }
}

impl RequestGuard for ApplicationKeys {
    type User = ApplicationCaller;

    async fn user(&self, request: &Request) -> laravel::Result<Option<ApplicationCaller>> {
        let Some(token) = request.bearer_token() else {
            return Ok(None);
        };
        let Some(key) = ApiKey::find_by_token(token).await? else {
            return Ok(None);
        };
        let Some(caller) = use_key(key, request).await? else {
            return Ok(None);
        };
        if !caller.user.root_admin {
            return Err(laravel::abort_with(
                403,
                "This account does not have permission to access the API.",
            ));
        }

        // Under the old panel's name and status for it.
        if two_factor::missing(&caller.user).await? {
            return Err(api_error(
                "TwoFactorAuthRequiredException",
                StatusCode::BAD_REQUEST,
                two_factor::REQUIRED,
            ));
        }

        Ok(Some(caller))
    }
}

/// The key's owner, once the key is checked against the caller's IP and marked used.
async fn use_key(mut key: ApiKey, request: &Request) -> laravel::Result<Option<ApplicationCaller>> {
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

    Ok(Some(ApplicationCaller { user, key }))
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
