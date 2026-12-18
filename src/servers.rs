//! Making, changing and deleting servers, for the admin API and the old panel's application API alike.

use laravel::db;
use laravel::model::{create, update};
use laravel::validation::invalid;

use crate::databases;
use crate::models::{Allocation, Database, Node, Server, ServerStatus, ServerVariable};
use crate::wings;

/// Everything a new server is made from, once the request is checked.
pub struct NewServer {
    pub name: String,
    pub description: String,
    pub external_id: Option<String>,
    pub owner_id: u64,
    pub egg_id: u64,
    pub image: String,
    pub startup: String,
    pub skip_scripts: bool,
    pub oom_disabled: bool,
    pub memory: u64,
    pub swap: i64,
    pub disk: u64,
    pub io: i32,
    pub cpu: i32,
    pub threads: Option<String>,
    pub allocation_limit: i32,
    pub database_limit: i32,
    pub backup_limit: i32,
    /// Each of the egg's variables and the server's value for it.
    pub variables: Vec<(u64, String)>,
    pub primary: Allocation,
    pub additional: Vec<Allocation>,
    pub start_on_completion: bool,
}

/// Makes the server, then has Wings install it. When Wings can't be reached, nothing is kept.
pub async fn create(new: NewServer) -> laravel::Result<Server> {
    let password = crate::models::Egg::find_or_fail(new.egg_id)
        .await?
        .managed_postgres()
        .then(|| laravel::str::random(32));
    let (uuid, short_id) = Server::new_identity();
    let server = db::transaction(async |_| {
        let server = create!(Server {
            uuid,
            database_password: password.clone(),
            short_id: &short_id,
            external_id: new.external_id.clone(),
            node_id: new.primary.node_id,
            owner_id: new.owner_id,
            egg_id: new.egg_id,
            allocation_id: new.primary.id,
            name: &new.name,
            description: &new.description,
            status: Some(ServerStatus::Installing),
            skip_scripts: new.skip_scripts,
            memory: new.memory,
            swap: new.swap,
            disk: new.disk,
            io: new.io,
            cpu: new.cpu,
            threads: new.threads.clone(),
            oom_disabled: new.oom_disabled,
            startup: &new.startup,
            image: &new.image,
            allocation_limit: new.allocation_limit,
            database_limit: new.database_limit,
            backup_limit: new.backup_limit,
        })
        .await?;

        let ids: Vec<u64> = std::iter::once(new.primary.id)
            .chain(new.additional.iter().map(|a| a.id))
            .collect();
        let claimed = Allocation::query()
            .filter(Allocation::id.is_in(ids.clone()) & Allocation::server_id.is_null())
            .update()
            .server_id(Some(server.id))
            .await?;
        if claimed != ids.len() as u64 {
            invalid!(allocation_id => "Another server just took one of these allocations. Pick again.");
        }

        save_variables(server.id, &new.variables).await?;

        Ok(server)
    })
    .await?;

    let node = Node::find_or_fail(server.node_id).await?;
    if let Err(error) = wings::create_server(&node, &server, new.start_on_completion).await {
        tracing::warn!(server = server.id, %error, "Wings couldn't create the server");
        Server::query().filter(Server::id.eq(server.id)).delete().await?;
        return Err(laravel::abort_with(
            502,
            format!("Couldn't reach Wings on {}, so the server wasn't created.", node.name),
        ));
    }

    Ok(server)
}

/// Replaces the server's variable values.
pub async fn save_variables(server_id: u64, values: &[(u64, String)]) -> laravel::Result<()> {
    ServerVariable::query()
        .filter(ServerVariable::server_id.eq(server_id))
        .delete()
        .await?;
    for (variable_id, value) in values {
        create!(ServerVariable {
            server_id,
            variable_id: *variable_id,
            value,
        })
        .await?;
    }

    Ok(())
}

/// The allocations `ids` names, which must be free and on `node_id`. Ids in `skip` are left out.
pub async fn free_allocations(
    field: &str,
    ids: &[u64],
    node_id: u64,
    skip: &[u64],
) -> laravel::Result<Vec<Allocation>> {
    let mut allocations = Vec::new();
    for (index, id) in ids.iter().enumerate() {
        if skip.contains(id) || allocations.iter().any(|a: &Allocation| a.id == *id) {
            continue;
        }
        let allocation = Allocation::find_or_fail(*id).await?;
        if allocation.node_id != node_id {
            invalid!(format!("{field}.{index}") => "This allocation is on another node.");
        }
        if allocation.server_id.is_some() {
            invalid!(format!("{field}.{index}") => "Another server uses this allocation.");
        }
        allocations.push(allocation);
    }

    Ok(allocations)
}

/// Where automatic deployment may put a server.
#[derive(Default)]
pub struct Deployment<'a> {
    pub location_ids: &'a [u64],
    /// Ports it must listen on, and ranges one of them must fall in. Any port when both are empty.
    pub ports: &'a [u16],
    pub ranges: &'a [(u16, u16)],
    /// Only on an IP address no other server uses.
    pub dedicated_ip: bool,
}

/// Why automatic deployment found nowhere to put a server.
#[derive(Debug, PartialEq, Eq)]
pub enum Undeployable {
    /// No public node in those locations has the memory and disk left.
    NoNode,
    /// The nodes that do have no free allocation that fits.
    NoAllocation,
}

/// A free allocation, at random, on a node with room for a server of this size.
pub async fn deploy(
    memory: u64,
    disk: u64,
    deployment: &Deployment<'_>,
) -> laravel::Result<Result<Allocation, Undeployable>> {
    let nodes: Vec<u64> = Node::viable(memory, disk, deployment.location_ids)
        .await?
        .into_iter()
        .map(|node| node.id)
        .collect();
    if nodes.is_empty() {
        return Ok(Err(Undeployable::NoNode));
    }

    let free = Allocation::query()
        .filter(Allocation::node_id.is_in(nodes.clone()) & Allocation::server_id.is_null())
        .order_by(db::random());
    let filtered = !deployment.ports.is_empty() || !deployment.ranges.is_empty() || deployment.dedicated_ip;
    if !filtered {
        return Ok(free.first().await?.ok_or(Undeployable::NoAllocation));
    }

    let mut free = free.get().await?;
    if !deployment.ports.is_empty() || !deployment.ranges.is_empty() {
        free.retain(|allocation| {
            let port = u16::try_from(allocation.port).unwrap_or(0);
            deployment.ports.contains(&port)
                || deployment
                    .ranges
                    .iter()
                    .any(|(start, end)| (*start..=*end).contains(&port))
        });
    }
    if deployment.dedicated_ip {
        let used: Vec<(u64, std::net::IpAddr)> = Allocation::query()
            .filter(Allocation::node_id.is_in(nodes) & Allocation::server_id.is_not_null())
            .get()
            .await?
            .into_iter()
            .map(|allocation| (allocation.node_id, allocation.ip))
            .collect();
        free.retain(|allocation| !used.contains(&(allocation.node_id, allocation.ip)));
    }

    Ok(free.into_iter().next().ok_or(Undeployable::NoAllocation))
}

/// Has Wings fetch the server's new configuration. Whether it could: the change is saved either way, and Wings
/// picks it up the next time the server starts.
pub async fn sync(server: &Server) -> laravel::Result<bool> {
    let node = Node::find_or_fail(server.node_id).await?;
    match wings::sync_server(&node, server).await {
        Ok(()) => Ok(true),
        Err(error) => {
            tracing::warn!(server = server.id, %error, "couldn't sync the server with Wings");
            Ok(false)
        }
    }
}

/// Suspends or unsuspends the server. When Wings can't be told, nothing changes.
pub async fn set_suspended(mut server: Server, suspended: bool) -> laravel::Result<()> {
    let status = suspended.then_some(ServerStatus::Suspended);
    let node = Node::find_or_fail(server.node_id).await?;
    db::transaction(async |_| {
        update!(server { status }).await?;
        if let Err(error) = wings::sync_server(&node, &server).await {
            tracing::warn!(server = server.id, %error, "Wings couldn't apply the suspension");
            return Err(laravel::abort_with(
                502,
                format!("Couldn't reach Wings on {}, so nothing changed.", node.name),
            ));
        }
        Ok(())
    })
    .await
}

/// Where server icons are kept on the default storage disk.
pub const ICON_DIRECTORY: &str = "server-icons";

/// Deletes the server, its files on the node and its databases. With `force`, it's deleted even when Wings or a
/// database host can't be reached, and what they hold is left there.
pub async fn delete(server: Server, force: bool) -> laravel::Result<()> {
    let node = Node::find_or_fail(server.node_id).await?;
    if let Err(error) = wings::delete_server(&node, &server).await {
        tracing::warn!(server = server.id, %error, "Wings couldn't delete the server");
        if !force {
            return Err(laravel::abort_with(
                502,
                format!(
                    "Couldn't reach Wings on {}. Delete it anyway to leave its files on the node.",
                    node.name
                ),
            ));
        }
    }

    // The rows go with the server either way.
    let databases = Database::query()
        .filter(Database::server_id.eq(server.id))
        .get()
        .await?;
    for database in databases {
        let name = database.database.clone();
        if let Err(error) = databases::delete(database).await {
            tracing::warn!(server = server.id, database = name, %error, "couldn't delete a server's database");
            if !force {
                return Err(laravel::abort_with(
                    502,
                    format!("Couldn't delete the database {name} from its host. Delete it anyway to leave it there."),
                ));
            }
        }
    }

    Server::query().filter(Server::id.eq(server.id)).delete().await?;
    if let Some(icon) = &server.icon {
        laravel::storage::delete(&format!("{ICON_DIRECTORY}/{icon}")).await?;
    }

    Ok(())
}
