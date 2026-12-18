//! Finds the `{server}` a client route names and what the logged-in user may do on it.

use laravel::auth::Authenticated;
use laravel::axum::extract::FromRequestParts;
use laravel::axum::http::request::Parts;
use laravel::http::Request;
use laravel::prelude::*;
use laravel::str::Uuid;
use serde::Deserialize;

use crate::activity::Activity;
use crate::models::{AdminAccess, Node, Server, ServerStatus, ServerTransfer, Subuser, User};
use crate::permissions::{ADMIN_WEBSOCKET, ALL, Permission};

/// A server the user may see, in any state, as its owner, an admin who may open every server, or a subuser. Most routes take
/// [`ClientServer`], which also needs it to be usable.
pub struct ServerAccess {
    pub server: Server,
    pub node: Node,
    pub user: User,
    /// Whether the user is an admin who may open every server: a root admin, or a role with that permission.
    pub staff: bool,
    /// What a subuser was given. `None` for the owner and staff, who may do everything.
    pub subuser_permissions: Option<Vec<Permission>>,
    /// Whether the server is moving to another node.
    pub transferring: bool,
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
        let server = Server::query()
            .filter(lookup)
            .with((Server::node, Server::egg))
            .first()
            .await?;
        let access = match server {
            Some(server) => {
                let node = Node::clone(&server.node);
                Self::resolve(server, node, user).await?
            }
            None => None,
        };

        // Someone else's server looks the same as one that doesn't exist.
        access.ok_or_else(|| laravel::abort(404))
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
    /// The user's access to the server, or `None` when they're neither its owner, staff, nor a subuser.
    pub async fn resolve(server: Server, node: Node, user: User) -> laravel::Result<Option<Self>> {
        let staff = AdminAccess::of(&user).await?.access_servers();
        let subuser_permissions = if server.owner_id == user.id || staff {
            None
        } else {
            let subuser = Subuser::first_where(Subuser::server_id.eq(server.id) & Subuser::user_id.eq(user.id)).await?;
            match subuser {
                Some(subuser) => Some(subuser.permissions.0),
                None => return Ok(None),
            }
        };

        let transferring = ServerTransfer::active(server.id).await?.is_some();

        Ok(Some(Self {
            server,
            node,
            user,
            staff,
            subuser_permissions,
            transferring,
        }))
    }

    /// Why the server can't be used right now, if it can't.
    pub fn conflict(&self) -> Option<&'static str> {
        if self.node.maintenance_mode {
            return Some("The server's node is in maintenance, so the server can't be used right now.");
        }
        if self.transferring {
            return Some("This server is moving to another node. It can be used again once it's there.");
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

    /// The permission keys the user has, as Wings reads them. Owners and staff have every one, and staff
    /// also see admin-only websocket events.
    pub fn permissions(&self) -> Vec<String> {
        if let Some(granted) = &self.subuser_permissions {
            return granted.iter().map(|permission| permission.key()).collect();
        }
        let mut permissions = vec![ALL.to_owned()];
        if self.staff {
            permissions.extend(ADMIN_WEBSOCKET.map(ToOwned::to_owned));
        }
        permissions
    }

    /// A wildcard also grants command input on Wings, even if the panel hides the console.
    pub fn websocket_permissions(&self) -> Vec<String> {
        if self
            .server
            .capabilities()
            .contains(&crate::workloads::Capability::Console)
        {
            return self.permissions();
        }
        use Permission::*;
        let mut keys: Vec<String> = [WebsocketConnect, ControlStart, ControlStop, ControlRestart, BackupRead]
            .into_iter()
            .filter(|p| self.can(*p))
            .map(Permission::key)
            .collect();
        if self.staff {
            keys.extend(ADMIN_WEBSOCKET.map(ToOwned::to_owned));
        }
        keys
    }

    pub fn can(&self, permission: Permission) -> bool {
        permission
            .capability()
            .is_none_or(|cap| self.server.capabilities().contains(&cap))
            && self
                .subuser_permissions
                .as_ref()
                .is_none_or(|granted| granted.contains(&permission))
    }

    /// Owners and staff, who may do everything, including giving any permission to a subuser.
    pub fn has_full_access(&self) -> bool {
        self.subuser_permissions.is_none()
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
