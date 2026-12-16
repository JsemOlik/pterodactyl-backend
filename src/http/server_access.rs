//! Finds the `{server}` a client route names and what the logged-in user may do on it.

use laravel::auth::Authenticated;
use laravel::axum::extract::FromRequestParts;
use laravel::axum::http::request::Parts;
use laravel::http::Request;
use laravel::prelude::*;
use laravel::str::Uuid;
use serde::Deserialize;

use crate::activity::Activity;
use crate::models::{Node, Server, ServerStatus, User};
use crate::permissions::{ADMIN_WEBSOCKET, ALL, Permission};

/// A server the user may see, in any state. Most routes take [`ClientServer`], which also needs it to be usable.
pub struct ServerAccess {
    pub server: Server,
    pub node: Node,
    pub user: User,
}

/// A server the user may see that's installed, not suspended, and on a node that isn't in maintenance.
pub struct ClientServer(pub ServerAccess);

#[derive(Deserialize)]
struct ServerParam {
    server: String,
}

impl<S: Send + Sync> FromRequestParts<S> for ServerAccess {
    type Rejection = laravel::Error;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> laravel::Result<Self> {
        let Authenticated(user) = Authenticated::<User>::from_request_parts(parts, state).await?;
        let Params(ServerParam { server }) = Params::<ServerParam>::from_request_parts(parts, state).await?;

        let lookup = match server.parse::<Uuid>() {
            Ok(uuid) => Server::uuid.eq(uuid),
            Err(_) if server.len() == 8 => Server::short_id.eq(server.to_lowercase()),
            Err(_) => return Err(laravel::abort(404)),
        };
        let server = Server::query().filter(lookup).with(Server::node).first().await?;
        // Someone else's server looks the same as one that doesn't exist.
        let Some(server) = server.filter(|server| server.owner_id == user.id || user.root_admin) else {
            return Err(laravel::abort(404));
        };
        let node = Node::clone(&server.node);

        Ok(Self { server, node, user })
    }
}

impl<S: Send + Sync> FromRequestParts<S> for ClientServer {
    type Rejection = laravel::Error;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> laravel::Result<Self> {
        let access = ServerAccess::from_request_parts(parts, state).await?;
        if let Some(conflict) = access.conflict() {
            return Err(laravel::abort_with(409, conflict));
        }

        Ok(Self(access))
    }
}

impl std::ops::Deref for ClientServer {
    type Target = ServerAccess;

    fn deref(&self) -> &ServerAccess {
        &self.0
    }
}

impl std::ops::DerefMut for ClientServer {
    fn deref_mut(&mut self) -> &mut ServerAccess {
        &mut self.0
    }
}

impl ServerAccess {
    /// Why the server can't be used right now, if it can't.
    pub fn conflict(&self) -> Option<&'static str> {
        if self.node.maintenance_mode {
            return Some("The server's node is in maintenance, so the server can't be used right now.");
        }
        match self.server.status {
            None => None,
            Some(ServerStatus::Suspended) => Some("This server is suspended."),
            Some(ServerStatus::Installing) => Some("This server hasn't finished installing."),
            Some(ServerStatus::InstallFailed | ServerStatus::ReinstallFailed) => {
                Some("This server's install failed. Reinstall it, or ask an administrator.")
            }
            Some(ServerStatus::RestoringBackup) => Some("This server is restoring a backup."),
        }
    }

    pub fn is_owner(&self) -> bool {
        self.server.owner_id == self.user.id
    }

    /// The permission keys the user has, as Wings reads them. Owners and root admins have every one, and root
    /// admins also see admin-only websocket events.
    pub fn permissions(&self) -> Vec<String> {
        let mut permissions = vec![ALL.to_owned()];
        if self.user.root_admin {
            permissions.extend(ADMIN_WEBSOCKET.map(ToOwned::to_owned));
        }
        permissions
    }

    pub fn can(&self, permission: Permission) -> bool {
        let key = permission.key();
        self.permissions().iter().any(|held| held == ALL || *held == key)
    }

    pub fn authorize(&self, permission: Permission) -> laravel::Result<()> {
        if self.can(permission) {
            Ok(())
        } else {
            Err(laravel::abort_with(
                403,
                "You don't have permission to do that on this server.",
            ))
        }
    }

    /// An activity entry by the user, about the server.
    pub fn activity(&self, event: &'static str, request: &Request) -> Activity {
        Activity::event(event, request).actor(&self.user).subject(&self.server)
    }
}
