//! Each resource as the old panel's application API rendered it, a batch at a time so that an include costs
//! one query however many resources it's for.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;

use laravel::prelude::*;
use serde_json::{Map, Value, json};

use super::{Fractal, child, date, item, list, model_date, null_resource};
use crate::models::{
    Allocation, Database, DatabaseHost, Egg, EggVariable, Location, Node, Resource, Server, ServerStatus,
    ServerTransfer, Subuser, Tag, User,
};
use crate::wings;

type Rendered<'a> = Pin<Box<dyn Future<Output = laravel::Result<Vec<Value>>> + Send + 'a>>;

/// The includes of a batch of resources, one map per resource, in the order they were asked for.
struct Relationships(Vec<Map<String, Value>>);

impl Relationships {
    fn new(len: usize) -> Self {
        Self((0..len).map(|_| Map::new()).collect())
    }

    /// The same value on every resource, like `null_resource` for an include the key may not see.
    fn all(&mut self, name: &str, value: &Value) {
        for relationships in &mut self.0 {
            relationships.insert(name.into(), value.clone());
        }
    }

    fn each(&mut self, name: &str, values: impl IntoIterator<Item = Value>) {
        for (relationships, value) in self.0.iter_mut().zip(values) {
            relationships.insert(name.into(), value);
        }
    }

    /// Wraps each resource's attributes, putting its includes under `relationships`. A resource that
    /// always shows `relationships` keeps an empty list there when nothing was included.
    fn finish(self, object: &str, attributes: Vec<Map<String, Value>>) -> Vec<Value> {
        attributes
            .into_iter()
            .zip(self.0)
            .map(|(mut attributes, relationships)| {
                if !relationships.is_empty() {
                    attributes.insert("relationships".into(), Value::Object(relationships));
                }
                item(object, attributes)
            })
            .collect()
    }
}

/// Rendered children grouped under the ID of the resource they belong to.
fn grouped(keys: impl IntoIterator<Item = u64>, rendered: Vec<Value>) -> HashMap<u64, Vec<Value>> {
    let mut groups: HashMap<u64, Vec<Value>> = HashMap::new();
    for (key, value) in keys.into_iter().zip(rendered) {
        groups.entry(key).or_default().push(value);
    }
    groups
}

fn lists(ids: &[u64], mut groups: HashMap<u64, Vec<Value>>) -> Vec<Value> {
    ids.iter()
        .map(|id| list(groups.remove(id).unwrap_or_default()))
        .collect()
}

fn keyed(keys: impl IntoIterator<Item = u64>, rendered: Vec<Value>) -> HashMap<u64, Value> {
    keys.into_iter().zip(rendered).collect()
}

fn one(map: &HashMap<u64, Value>, key: Option<u64>) -> Value {
    key.and_then(|key| map.get(&key).cloned()).unwrap_or_else(null_resource)
}

fn attributes(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        _ => Map::new(),
    }
}

pub fn users<'a>(fractal: &'a Fractal, at: &'a str, users: Vec<User>) -> Rendered<'a> {
    Box::pin(async move {
        let ids: Vec<u64> = users.iter().map(|user| user.id).collect();
        let mut relationships = Relationships::new(users.len());

        if fractal.wants(at, "servers") {
            if fractal.can_read(Resource::Servers) {
                let owned = Server::query()
                    .filter(Server::owner_id.is_in(ids.clone()))
                    .order_by(Server::id)
                    .get()
                    .await?;
                let keys: Vec<u64> = owned.iter().map(|server| server.owner_id).collect();
                let rendered = servers(fractal, &child(at, "servers"), owned).await?;
                relationships.each("servers", lists(&ids, grouped(keys, rendered)));
            } else {
                relationships.all("servers", &null_resource());
            }
        }

        let attributes = users
            .into_iter()
            .map(|user| {
                let (first_name, last_name) = split_name(&user.name);
                attributes(json!({
                    "id": user.id,
                    "external_id": user.external_id,
                    "uuid": user.uuid.to_string(),
                    "username": user.username,
                    "email": user.email,
                    "first_name": first_name,
                    "last_name": last_name,
                    "language": user.language,
                    "root_admin": user.root_admin,
                    "2fa": user.totp_enabled_at.is_some(),
                    "avatar": null,
                    "relationships": [],
                    "created_at": date(user.created_at),
                    "updated_at": date(user.updated_at),
                }))
            })
            .collect();

        Ok(relationships.finish("user", attributes))
    })
}

/// The old panel kept first and last names apart; this one keeps one name, split at its first space.
pub fn split_name(name: &str) -> (&str, &str) {
    let name = name.trim();
    name.split_once(char::is_whitespace)
        .map_or((name, ""), |(first, last)| (first, last.trim_start()))
}

pub fn locations<'a>(fractal: &'a Fractal, at: &'a str, locations: Vec<Location>) -> Rendered<'a> {
    Box::pin(async move {
        let ids: Vec<u64> = locations.iter().map(|location| location.id).collect();
        let mut relationships = Relationships::new(locations.len());

        let wants_nodes = fractal.wants(at, "nodes");
        let wants_servers = fractal.wants(at, "servers");
        let located = if wants_nodes || wants_servers {
            Node::query()
                .filter(Node::location_id.is_in(ids.clone()))
                .order_by(Node::id)
                .get()
                .await?
        } else {
            Vec::new()
        };

        if wants_nodes {
            if fractal.can_read(Resource::Nodes) {
                let keys: Vec<u64> = located.iter().map(|node| node.location_id).collect();
                let rendered = nodes(fractal, &child(at, "nodes"), located.clone()).await?;
                relationships.each("nodes", lists(&ids, grouped(keys, rendered)));
            } else {
                relationships.all("nodes", &null_resource());
            }
        }
        if wants_servers {
            if fractal.can_read(Resource::Servers) {
                let location_of: HashMap<u64, u64> = located.iter().map(|node| (node.id, node.location_id)).collect();
                let hosted = Server::query()
                    .filter(Server::node_id.is_in(location_of.keys().copied().collect::<Vec<_>>()))
                    .order_by(Server::id)
                    .get()
                    .await?;
                let keys: Vec<u64> = hosted.iter().map(|server| location_of[&server.node_id]).collect();
                let rendered = servers(fractal, &child(at, "servers"), hosted).await?;
                relationships.each("servers", lists(&ids, grouped(keys, rendered)));
            } else {
                relationships.all("servers", &null_resource());
            }
        }

        let attributes = locations
            .into_iter()
            .map(|location| {
                attributes(json!({
                    "id": location.id,
                    "short": location.short,
                    "long": location.long,
                    "relationships": [],
                    "updated_at": date(location.updated_at),
                    "created_at": date(location.created_at),
                }))
            })
            .collect();

        Ok(relationships.finish("location", attributes))
    })
}

pub fn nodes<'a>(fractal: &'a Fractal, at: &'a str, mut nodes: Vec<Node>) -> Rendered<'a> {
    Box::pin(async move {
        nodes.load_sum(Node::servers, Server::memory).await?;
        nodes.load_sum(Node::servers, Server::disk).await?;
        let ids: Vec<u64> = nodes.iter().map(|node| node.id).collect();
        let mut relationships = Relationships::new(nodes.len());

        if fractal.wants(at, "allocations") {
            if fractal.can_read(Resource::Allocations) {
                let owned = Allocation::query()
                    .filter(Allocation::node_id.is_in(ids.clone()))
                    .order_by(Allocation::id)
                    .get()
                    .await?;
                let keys: Vec<u64> = owned.iter().map(|allocation| allocation.node_id).collect();
                let rendered = allocations(fractal, &child(at, "allocations"), owned).await?;
                relationships.each("allocations", lists(&ids, grouped(keys, rendered)));
            } else {
                relationships.all("allocations", &null_resource());
            }
        }
        if fractal.wants(at, "location") {
            if fractal.can_read(Resource::Locations) {
                let found = Location::query()
                    .filter(Location::id.is_in(nodes.iter().map(|node| node.location_id).collect::<Vec<_>>()))
                    .get()
                    .await?;
                let keys: Vec<u64> = found.iter().map(|location| location.id).collect();
                let rendered = keyed(keys, locations(fractal, &child(at, "location"), found).await?);
                relationships.each(
                    "location",
                    nodes.iter().map(|node| one(&rendered, Some(node.location_id))),
                );
            } else {
                relationships.all("location", &null_resource());
            }
        }
        if fractal.wants(at, "servers") {
            if fractal.can_read(Resource::Servers) {
                let hosted = Server::query()
                    .filter(Server::node_id.is_in(ids.clone()))
                    .order_by(Server::id)
                    .get()
                    .await?;
                let keys: Vec<u64> = hosted.iter().map(|server| server.node_id).collect();
                let rendered = servers(fractal, &child(at, "servers"), hosted).await?;
                relationships.each("servers", lists(&ids, grouped(keys, rendered)));
            } else {
                relationships.all("servers", &null_resource());
            }
        }
        // The old panel tagged nodes too; this one tags eggs only, so a node's tags are always empty.
        for name in ["tags", "deployment_tags"] {
            if fractal.wants(at, name) {
                let value = if fractal.can_read(Resource::Eggs) {
                    list(Vec::new())
                } else {
                    null_resource()
                };
                relationships.all(name, &value);
            }
        }

        let attributes = nodes
            .into_iter()
            .map(|node| {
                let memory = node.servers.sum(Server::memory);
                let disk = node.servers.sum(Server::disk);
                attributes(json!({
                    "id": node.id,
                    "uuid": node.uuid.to_string(),
                    "public": node.public,
                    "name": node.name,
                    "description": node.description,
                    "location_id": node.location_id,
                    "fqdn": node.fqdn,
                    "scheme": node.scheme,
                    "behind_proxy": node.behind_proxy,
                    "maintenance_mode": node.maintenance_mode,
                    "memory": node.memory,
                    "memory_overallocate": node.memory_overallocate,
                    "disk": node.disk,
                    "disk_overallocate": node.disk_overallocate,
                    "upload_size": node.upload_size,
                    "daemon_listen": node.daemon_listen,
                    "daemon_sftp": node.daemon_sftp,
                    "daemon_base": node.daemon_base,
                    "created_at": date(node.created_at),
                    "updated_at": date(node.updated_at),
                    "allocated_resources": { "memory": memory, "disk": disk },
                    "relationships": [],
                }))
            })
            .collect();

        Ok(relationships.finish("node", attributes))
    })
}

pub fn allocations<'a>(fractal: &'a Fractal, at: &'a str, allocations: Vec<Allocation>) -> Rendered<'a> {
    Box::pin(async move {
        let mut relationships = Relationships::new(allocations.len());

        if fractal.wants(at, "node") {
            if fractal.can_read(Resource::Nodes) {
                let found = Node::query()
                    .filter(
                        Node::id.is_in(
                            allocations
                                .iter()
                                .map(|allocation| allocation.node_id)
                                .collect::<Vec<_>>(),
                        ),
                    )
                    .get()
                    .await?;
                let keys: Vec<u64> = found.iter().map(|node| node.id).collect();
                let rendered = keyed(keys, nodes(fractal, &child(at, "node"), found).await?);
                relationships.each(
                    "node",
                    allocations
                        .iter()
                        .map(|allocation| one(&rendered, Some(allocation.node_id))),
                );
            } else {
                relationships.all("node", &null_resource());
            }
        }
        if fractal.wants(at, "server") {
            if fractal.can_read(Resource::Servers) {
                let found = Server::query()
                    .filter(
                        Server::id.is_in(
                            allocations
                                .iter()
                                .filter_map(|allocation| allocation.server_id)
                                .collect::<Vec<_>>(),
                        ),
                    )
                    .get()
                    .await?;
                let keys: Vec<u64> = found.iter().map(|server| server.id).collect();
                let rendered = keyed(keys, servers(fractal, &child(at, "server"), found).await?);
                relationships.each(
                    "server",
                    allocations
                        .iter()
                        .map(|allocation| one(&rendered, allocation.server_id)),
                );
            } else {
                relationships.all("server", &null_resource());
            }
        }

        let attributes = allocations
            .into_iter()
            .map(|allocation| {
                attributes(json!({
                    "id": allocation.id,
                    "ip": allocation.ip.to_string(),
                    "alias": allocation.ip_alias,
                    "port": allocation.port,
                    "notes": allocation.notes,
                    "assigned": allocation.server_id.is_some(),
                }))
            })
            .collect();

        Ok(relationships.finish("allocation", attributes))
    })
}

pub fn servers<'a>(fractal: &'a Fractal, at: &'a str, mut servers: Vec<Server>) -> Rendered<'a> {
    Box::pin(async move {
        servers
            .load((
                Server::egg.with(Egg::variables),
                Server::node.with(Node::location),
                Server::variables,
            ))
            .await?;
        let ids: Vec<u64> = servers.iter().map(|server| server.id).collect();
        let mut relationships = Relationships::new(servers.len());

        if fractal.wants(at, "allocations") {
            if fractal.can_read(Resource::Allocations) {
                let used = Allocation::query()
                    .filter(Allocation::server_id.is_in(ids.clone()))
                    .order_by(Allocation::id)
                    .get()
                    .await?;
                let keys: Vec<u64> = used.iter().filter_map(|allocation| allocation.server_id).collect();
                let rendered = allocations(fractal, &child(at, "allocations"), used).await?;
                relationships.each("allocations", lists(&ids, grouped(keys, rendered)));
            } else {
                relationships.all("allocations", &null_resource());
            }
        }
        if fractal.wants(at, "user") {
            if fractal.can_read(Resource::Users) {
                let owners = User::query()
                    .filter(User::id.is_in(servers.iter().map(|server| server.owner_id).collect::<Vec<_>>()))
                    .get()
                    .await?;
                let keys: Vec<u64> = owners.iter().map(|user| user.id).collect();
                let rendered = keyed(keys, users(fractal, &child(at, "user"), owners).await?);
                relationships.each(
                    "user",
                    servers.iter().map(|server| one(&rendered, Some(server.owner_id))),
                );
            } else {
                relationships.all("user", &null_resource());
            }
        }
        if fractal.wants(at, "subusers") {
            if fractal.can_read(Resource::Users) {
                let found = Subuser::query()
                    .filter(Subuser::server_id.is_in(ids.clone()))
                    .order_by(Subuser::id)
                    .get()
                    .await?;
                let keys: Vec<u64> = found.iter().map(|subuser| subuser.server_id).collect();
                let rendered = subusers(fractal, &child(at, "subusers"), found).await?;
                relationships.each("subusers", lists(&ids, grouped(keys, rendered)));
            } else {
                relationships.all("subusers", &null_resource());
            }
        }
        if fractal.wants(at, "egg") {
            if fractal.can_read(Resource::Eggs) {
                let found = Egg::query()
                    .filter(Egg::id.is_in(servers.iter().map(|server| server.egg_id).collect::<Vec<_>>()))
                    .get()
                    .await?;
                let keys: Vec<u64> = found.iter().map(|egg| egg.id).collect();
                let rendered = keyed(keys, eggs(fractal, &child(at, "egg"), found).await?);
                relationships.each("egg", servers.iter().map(|server| one(&rendered, Some(server.egg_id))));
            } else {
                relationships.all("egg", &null_resource());
            }
        }
        if fractal.wants(at, "variables") {
            if fractal.can_read(Resource::Servers) {
                let mut rendered = Vec::with_capacity(servers.len());
                for server in &servers {
                    let variables = server_variables(fractal, &child(at, "variables"), server);
                    rendered.push(list(variables));
                }
                relationships.each("variables", rendered);
            } else {
                relationships.all("variables", &null_resource());
            }
        }
        if fractal.wants(at, "location") {
            if fractal.can_read(Resource::Locations) {
                let found: Vec<Location> = servers.iter().map(|server| (*server.node.location).clone()).collect();
                let rendered = locations(fractal, &child(at, "location"), found).await?;
                relationships.each("location", rendered);
            } else {
                relationships.all("location", &null_resource());
            }
        }
        if fractal.wants(at, "node") {
            if fractal.can_read(Resource::Nodes) {
                let found: Vec<Node> = servers.iter().map(|server| (*server.node).clone()).collect();
                let rendered = nodes(fractal, &child(at, "node"), found).await?;
                relationships.each("node", rendered);
            } else {
                relationships.all("node", &null_resource());
            }
        }
        if fractal.wants(at, "databases") {
            if fractal.can_read(Resource::ServerDatabases) {
                let found = Database::query()
                    .filter(Database::server_id.is_in(ids.clone()))
                    .order_by(Database::id)
                    .get()
                    .await?;
                let keys: Vec<u64> = found.iter().map(|database| database.server_id).collect();
                // The old panel named these `databases` here, and `server_database` everywhere else.
                let rendered = databases(fractal, &child(at, "databases"), found, "databases").await?;
                relationships.each("databases", lists(&ids, grouped(keys, rendered)));
            } else {
                relationships.all("databases", &null_resource());
            }
        }
        if fractal.wants(at, "transfer") {
            if fractal.can_read(Resource::Servers) {
                let found = ServerTransfer::query()
                    .filter(ServerTransfer::server_id.is_in(ids.clone()))
                    .order_by(ServerTransfer::id)
                    .get()
                    .await?;
                // The latest transfer of each server wins.
                let latest: HashMap<u64, Value> = found
                    .into_iter()
                    .map(|transfer| (transfer.server_id, server_transfer(transfer)))
                    .collect();
                relationships.each("transfer", ids.iter().map(|id| one(&latest, Some(*id))));
            } else {
                relationships.all("transfer", &null_resource());
            }
        }

        let attributes = servers.iter().map(server_attributes).collect();

        Ok(relationships.finish("server", attributes))
    })
}

fn server_attributes(server: &Server) -> Map<String, Value> {
    let mut environment = wings::server::environment(server);
    environment.insert("P_SERVER_ALLOCATION_LIMIT".into(), server.allocation_limit.into());
    let installed = !matches!(
        server.status,
        Some(ServerStatus::Installing | ServerStatus::InstallFailed)
    );

    attributes(json!({
        "id": server.id,
        "external_id": server.external_id,
        "uuid": server.uuid.to_string(),
        "identifier": server.short_id,
        "name": server.name,
        "description": server.description,
        "status": server.status,
        "suspended": server.status == Some(ServerStatus::Suspended),
        "limits": {
            "memory": server.memory,
            "swap": server.swap,
            "disk": server.disk,
            "io": server.io,
            "cpu": server.cpu,
            "threads": server.threads,
            "oom_disabled": server.oom_disabled,
        },
        "feature_limits": {
            "databases": server.database_limit,
            "allocations": server.allocation_limit,
            "backups": server.backup_limit,
        },
        "user": server.owner_id,
        "node": server.node_id,
        "allocation": server.allocation_id,
        "egg": server.egg_id,
        "container": {
            "startup_command": server.startup,
            "image": server.image,
            "installed": u8::from(installed),
            "environment": environment,
            "skip_scripts": server.skip_scripts,
        },
        "relationships": [],
        "updated_at": date(server.updated_at),
        "created_at": date(server.created_at),
    }))
}

/// The server's variables: each of its egg's, in order, with the value the server set.
fn server_variables(fractal: &Fractal, at: &str, server: &Server) -> Vec<Value> {
    wings::server::server_variables(server)
        .into_iter()
        .map(|(variable, _)| {
            let mut attributes = egg_variable_attributes(variable);
            // What the server set, or null where it takes the default.
            let value = server.variables.iter().find(|value| value.variable_id == variable.id);
            attributes.insert("server_value".into(), json!(value.map(|value| &value.value)));
            if fractal.wants(at, "parent") {
                let parent = if fractal.can_read(Resource::Eggs) {
                    item("variable", attributes.clone())
                } else {
                    null_resource()
                };
                attributes.insert("relationships".into(), json!({ "parent": parent }));
            }
            item("server_variable", attributes)
        })
        .collect()
}

fn server_transfer(transfer: ServerTransfer) -> Value {
    item(
        "server_transfer",
        attributes(json!({
            "id": transfer.id,
            "server_id": transfer.server_id,
            "old_node": transfer.old_node_id,
            "new_node": transfer.new_node_id,
            "old_allocation": transfer.old_allocation_id,
            "new_allocation": transfer.new_allocation_id,
            "successful": transfer.successful,
            "archived": transfer.successful.is_some(),
            "created_at": date(transfer.created_at),
            "updated_at": date(transfer.updated_at),
        })),
    )
}

pub fn subusers<'a>(fractal: &'a Fractal, at: &'a str, subusers: Vec<Subuser>) -> Rendered<'a> {
    Box::pin(async move {
        let mut relationships = Relationships::new(subusers.len());

        if fractal.wants(at, "user") {
            if fractal.can_read(Resource::Users) {
                let found = User::query()
                    .filter(User::id.is_in(subusers.iter().map(|subuser| subuser.user_id).collect::<Vec<_>>()))
                    .get()
                    .await?;
                let keys: Vec<u64> = found.iter().map(|user| user.id).collect();
                let rendered = keyed(keys, users(fractal, &child(at, "user"), found).await?);
                relationships.each(
                    "user",
                    subusers.iter().map(|subuser| one(&rendered, Some(subuser.user_id))),
                );
            } else {
                relationships.all("user", &null_resource());
            }
        }
        if fractal.wants(at, "server") {
            if fractal.can_read(Resource::Servers) {
                let found = Server::query()
                    .filter(Server::id.is_in(subusers.iter().map(|subuser| subuser.server_id).collect::<Vec<_>>()))
                    .get()
                    .await?;
                let keys: Vec<u64> = found.iter().map(|server| server.id).collect();
                let rendered = keyed(keys, servers(fractal, &child(at, "server"), found).await?);
                relationships.each(
                    "server",
                    subusers.iter().map(|subuser| one(&rendered, Some(subuser.server_id))),
                );
            } else {
                relationships.all("server", &null_resource());
            }
        }

        let attributes = subusers
            .into_iter()
            .map(|subuser| {
                attributes(json!({
                    "id": subuser.id,
                    "user_id": subuser.user_id,
                    "server_id": subuser.server_id,
                    "permissions": subuser.permissions.0,
                    "created_at": date(subuser.created_at),
                    "updated_at": date(subuser.updated_at),
                }))
            })
            .collect();

        Ok(relationships.finish("subuser", attributes))
    })
}

pub fn eggs<'a>(fractal: &'a Fractal, at: &'a str, mut eggs: Vec<Egg>) -> Rendered<'a> {
    Box::pin(async move {
        let ids: Vec<u64> = eggs.iter().map(|egg| egg.id).collect();
        let mut relationships = Relationships::new(eggs.len());

        if fractal.wants(at, "servers") {
            if fractal.can_read(Resource::Servers) {
                let found = Server::query()
                    .filter(Server::egg_id.is_in(ids.clone()))
                    .order_by(Server::id)
                    .get()
                    .await?;
                let keys: Vec<u64> = found.iter().map(|server| server.egg_id).collect();
                let rendered = servers(fractal, &child(at, "servers"), found).await?;
                relationships.each("servers", lists(&ids, grouped(keys, rendered)));
            } else {
                relationships.all("servers", &null_resource());
            }
        }
        // These showed what an egg inherited from another. Eggs here are whole, so there's never anything.
        for name in ["config", "script"] {
            if fractal.wants(at, name) {
                relationships.all(name, &null_resource());
            }
        }
        if fractal.wants(at, "variables") {
            if fractal.can_read(Resource::Eggs) {
                eggs.load(Egg::variables).await?;
                relationships.each(
                    "variables",
                    eggs.iter().map(|egg| {
                        let mut variables: Vec<&EggVariable> = egg.variables.iter().collect();
                        variables.sort_by_key(|variable| (variable.sort_order, variable.id));
                        list(
                            variables
                                .into_iter()
                                .map(|variable| item("egg_variable", egg_variable_attributes(variable)))
                                .collect(),
                        )
                    }),
                );
            } else {
                relationships.all("variables", &null_resource());
            }
        }
        if fractal.wants(at, "tags") {
            if fractal.can_read(Resource::Eggs) {
                eggs.load(Egg::tags).await?;
                let mut rendered = Vec::with_capacity(eggs.len());
                for egg in &eggs {
                    let found: Vec<Tag> = egg.tags.iter().cloned().collect();
                    rendered.push(list(tags(fractal, &child(at, "tags"), found).await?));
                }
                relationships.each("tags", rendered);
            } else {
                relationships.all("tags", &null_resource());
            }
        }

        let attributes = eggs.iter().map(egg_attributes).collect();

        Ok(relationships.finish("egg", attributes))
    })
}

fn egg_attributes(egg: &Egg) -> Map<String, Value> {
    // PHP wrote an empty map as a list.
    let docker_images = if egg.docker_images.is_empty() {
        json!([])
    } else {
        Value::Object(
            egg.docker_images
                .iter()
                .map(|image| (image.name.clone(), image.image.clone().into()))
                .collect(),
        )
    };
    let files = if is_empty(&egg.config_files) {
        json!({})
    } else {
        egg.config_files.clone()
    };

    attributes(json!({
        "id": egg.id,
        "uuid": egg.uuid.to_string(),
        "name": egg.name,
        "author": egg.author,
        "description": egg.description,
        "docker_image": egg.docker_images.first().map(|image| image.image.as_str()).unwrap_or_default(),
        "docker_images": docker_images,
        "config": {
            "files": files,
            "startup": php_array(&egg.config_startup),
            "stop": egg.config_stop,
            "logs": php_array(&egg.config_logs),
            "file_denylist": egg.file_denylist.0,
            "extends": null,
        },
        "startup": egg.startup,
        "script": {
            "privileged": egg.script_is_privileged,
            "install": egg.script_install,
            "entry": egg.script_entry,
            "container": egg.script_container,
            "extends": null,
        },
        "relationships": [],
        "created_at": date(egg.created_at),
        "updated_at": date(egg.updated_at),
    }))
}

fn is_empty(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Object(map) => map.is_empty(),
        Value::Array(items) => items.is_empty(),
        _ => false,
    }
}

/// PHP decoded these into arrays, so an empty object came back out as `[]`.
fn php_array(value: &Value) -> Value {
    match value {
        Value::Object(map) if map.is_empty() => json!([]),
        other => other.clone(),
    }
}

fn egg_variable_attributes(variable: &EggVariable) -> Map<String, Value> {
    attributes(json!({
        "id": variable.id,
        "egg_id": variable.egg_id,
        "name": variable.name,
        "description": variable.description,
        "env_variable": variable.env_variable,
        "default_value": variable.default_value,
        "user_viewable": variable.user_viewable,
        "user_editable": variable.user_editable,
        "rules": variable.rules,
        "sort_order": variable.sort_order,
        "created_at": model_date(variable.created_at),
        "updated_at": model_date(variable.updated_at),
    }))
}

pub fn tags<'a>(fractal: &'a Fractal, at: &'a str, mut tags: Vec<Tag>) -> Rendered<'a> {
    Box::pin(async move {
        let mut relationships = Relationships::new(tags.len());

        if fractal.wants(at, "eggs") {
            if fractal.can_read(Resource::Eggs) {
                tags.load(Tag::eggs).await?;
                let mut rendered = Vec::with_capacity(tags.len());
                for tag in &tags {
                    let mut found: Vec<Egg> = tag.eggs.iter().cloned().collect();
                    found.sort_by_key(|egg| egg.id);
                    rendered.push(list(eggs(fractal, &child(at, "eggs"), found).await?));
                }
                relationships.each("eggs", rendered);
            } else {
                relationships.all("eggs", &null_resource());
            }
        }
        // Only eggs carry tags here.
        if fractal.wants(at, "nodes") {
            let value = if fractal.can_read(Resource::Nodes) {
                list(Vec::new())
            } else {
                null_resource()
            };
            relationships.all("nodes", &value);
        }

        let attributes = tags
            .into_iter()
            .map(|tag| {
                attributes(json!({
                    "id": tag.id,
                    "name": tag.name,
                    "slug": tag.slug,
                    "color": tag.color,
                    "is_predefined": false,
                    "legacy_nest_id": tag.legacy_nest_id,
                    "relationships": [],
                    "created_at": date(tag.created_at),
                    "updated_at": date(tag.updated_at),
                }))
            })
            .collect();

        Ok(relationships.finish("tag", attributes))
    })
}

pub fn databases<'a>(fractal: &'a Fractal, at: &'a str, databases: Vec<Database>, object: &'a str) -> Rendered<'a> {
    Box::pin(async move {
        let mut relationships = Relationships::new(databases.len());

        if fractal.wants(at, "password") {
            relationships.each(
                "password",
                databases.iter().map(|database| {
                    item(
                        "database_password",
                        attributes(json!({ "password": *database.password })),
                    )
                }),
            );
        }
        if fractal.wants(at, "host") {
            if fractal.can_read(Resource::DatabaseHosts) {
                let found = DatabaseHost::query()
                    .filter(
                        DatabaseHost::id.is_in(
                            databases
                                .iter()
                                .map(|database| database.database_host_id)
                                .collect::<Vec<_>>(),
                        ),
                    )
                    .get()
                    .await?;
                let keys: Vec<u64> = found.iter().map(|host| host.id).collect();
                let rendered = keyed(keys, database_hosts(fractal, &child(at, "host"), found).await?);
                relationships.each(
                    "host",
                    databases
                        .iter()
                        .map(|database| one(&rendered, Some(database.database_host_id))),
                );
            } else {
                relationships.all("host", &null_resource());
            }
        }

        let attributes = databases
            .into_iter()
            .map(|database| {
                attributes(json!({
                    "id": database.id,
                    "server": database.server_id,
                    "host": database.database_host_id,
                    "database": database.database,
                    "username": database.username,
                    "remote": database.remote,
                    "max_connections": database.max_connections,
                    "created_at": date(database.created_at),
                    "updated_at": date(database.updated_at),
                }))
            })
            .collect();

        Ok(relationships.finish(object, attributes))
    })
}

pub fn database_hosts<'a>(fractal: &'a Fractal, at: &'a str, hosts: Vec<DatabaseHost>) -> Rendered<'a> {
    Box::pin(async move {
        let ids: Vec<u64> = hosts.iter().map(|host| host.id).collect();
        let mut relationships = Relationships::new(hosts.len());

        if fractal.wants(at, "databases") {
            if fractal.can_read(Resource::ServerDatabases) {
                let found = Database::query()
                    .filter(Database::database_host_id.is_in(ids.clone()))
                    .order_by(Database::id)
                    .get()
                    .await?;
                let keys: Vec<u64> = found.iter().map(|database| database.database_host_id).collect();
                let rendered = databases(fractal, &child(at, "databases"), found, "server_database").await?;
                relationships.each("databases", lists(&ids, grouped(keys, rendered)));
            } else {
                relationships.all("databases", &null_resource());
            }
        }

        let attributes = hosts
            .into_iter()
            .map(|host| {
                attributes(json!({
                    "id": host.id,
                    "name": host.name,
                    "host": host.host,
                    "port": host.port,
                    "username": host.username,
                    "node": host.node_id,
                    "created_at": date(host.created_at),
                    "updated_at": date(host.updated_at),
                }))
            })
            .collect();

        Ok(relationships.finish("database_host", attributes))
    })
}
