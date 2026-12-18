use laravel::db::Json;
use laravel::model::{BelongsToMany, model};
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::models::{Access, User};

/// A set of admin permissions that root admins hand out to staff. A user's permissions are those of all their roles.
#[model]
pub struct AdminRole {
    pub id: u64,
    pub name: String,
    pub description: Option<String>,
    pub permissions: Json<AdminPermissions>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    #[belongs_to_many]
    pub users: BelongsToMany<User>,
}

/// What a role may do in each admin area. Roles, application keys and admin access itself stay with root admins.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(default)]
pub struct AdminPermissions {
    pub users: Access,
    pub servers: Access,
    /// Nodes and their allocations.
    pub nodes: Access,
    pub locations: Access,
    /// Eggs and the tags that group them.
    pub eggs: Access,
    pub mounts: Access,
    pub database_hosts: Access,
    pub settings: Access,
    /// Open any server's console, files and everything else, as its owner can.
    pub access_servers: bool,
}

impl AdminPermissions {
    pub fn everything() -> Self {
        Self {
            users: Access::Write,
            servers: Access::Write,
            nodes: Access::Write,
            locations: Access::Write,
            eggs: Access::Write,
            mounts: Access::Write,
            database_hosts: Access::Write,
            settings: Access::Write,
            access_servers: true,
        }
    }

    /// The most either allows.
    fn union(self, other: &Self) -> Self {
        Self {
            users: self.users.max(other.users),
            servers: self.servers.max(other.servers),
            nodes: self.nodes.max(other.nodes),
            locations: self.locations.max(other.locations),
            eggs: self.eggs.max(other.eggs),
            mounts: self.mounts.max(other.mounts),
            database_hosts: self.database_hosts.max(other.database_hosts),
            settings: self.settings.max(other.settings),
            access_servers: self.access_servers || other.access_servers,
        }
    }

    fn area(&self, area: Area) -> Access {
        match area {
            Area::Users => self.users,
            Area::Servers => self.servers,
            Area::Nodes => self.nodes,
            Area::Locations => self.locations,
            Area::Eggs => self.eggs,
            Area::Mounts => self.mounts,
            Area::DatabaseHosts => self.database_hosts,
            Area::Settings => self.settings,
            Area::Root => Access::None,
        }
    }

    fn any(&self) -> bool {
        self.access_servers
            || [
                self.users,
                self.servers,
                self.nodes,
                self.locations,
                self.eggs,
                self.mounts,
                self.database_hosts,
                self.settings,
            ]
            .iter()
            .any(|access| *access != Access::None)
    }
}

/// A part of the admin area, for checking a user's access to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Area {
    Users,
    Servers,
    Nodes,
    Locations,
    Eggs,
    Mounts,
    DatabaseHosts,
    Settings,
    /// Roles, application keys and anything else only root admins may touch.
    Root,
}

/// What a user may do as an admin: everything for root admins, otherwise what their roles allow together.
#[derive(Clone, Debug, Default)]
pub struct AdminAccess {
    pub root: bool,
    pub permissions: AdminPermissions,
}

impl AdminAccess {
    pub async fn of(user: &User) -> laravel::Result<Self> {
        if user.root_admin {
            return Ok(Self {
                root: true,
                permissions: AdminPermissions::everything(),
            });
        }

        let roles = user.admin_roles().query().get().await?;
        let permissions = roles
            .iter()
            .fold(AdminPermissions::default(), |all, role| all.union(&role.permissions.0));

        Ok(Self {
            root: false,
            permissions,
        })
    }

    pub fn can(&self, area: Area, access: Access) -> bool {
        self.root || self.permissions.area(area) >= access
    }

    /// Whether the user sees the admin area at all.
    pub fn any(&self) -> bool {
        self.root || self.permissions.any()
    }

    /// Whether the user may open every server, as its owner can.
    pub fn access_servers(&self) -> bool {
        self.root || self.permissions.access_servers
    }
}
