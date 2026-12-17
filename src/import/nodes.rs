//! Locations, nodes with their tokens, allocations and mounts.

use std::net::IpAddr;

use laravel::db;
use laravel::model::row;
use laravel::time::Timestamp;

use super::users::parse_uuid;
use super::{Report, Source, chunks, or_now};
use crate::models::{Allocation, Location, Mount, Node, Scheme};

#[derive(db::FromRow)]
struct OldLocation {
    id: u64,
    short: String,
    long: Option<String>,
    created_at: Option<Timestamp>,
    updated_at: Option<Timestamp>,
}

#[derive(db::FromRow)]
struct OldNode {
    id: u64,
    uuid: String,
    public: bool,
    name: String,
    description: Option<String>,
    location_id: u64,
    fqdn: String,
    scheme: String,
    behind_proxy: bool,
    maintenance_mode: bool,
    memory: u64,
    memory_overallocate: i32,
    disk: u64,
    disk_overallocate: i32,
    upload_size: u32,
    daemon_token_id: String,
    daemon_token: String,
    #[db(rename = "daemonListen")]
    daemon_listen: u16,
    #[db(rename = "daemonSFTP")]
    daemon_sftp: u16,
    #[db(rename = "daemonBase")]
    daemon_base: String,
    created_at: Option<Timestamp>,
    updated_at: Option<Timestamp>,
}

#[derive(db::FromRow)]
struct OldAllocation {
    id: u64,
    node_id: u64,
    ip: String,
    ip_alias: Option<String>,
    port: u32,
    notes: Option<String>,
    created_at: Option<Timestamp>,
    updated_at: Option<Timestamp>,
}

#[derive(db::FromRow)]
struct OldMount {
    id: u64,
    uuid: String,
    name: String,
    description: Option<String>,
    source: String,
    target: String,
    read_only: bool,
    user_mountable: bool,
}

#[derive(db::FromRow)]
pub(super) struct Pivot {
    pub left: u64,
    pub right: u64,
}

pub async fn import(source: &Source, report: &mut Report) -> laravel::Result<()> {
    locations(source, report).await?;
    nodes(source, report).await?;
    allocations(source, report).await?;
    mounts(source, report).await
}

async fn locations(source: &Source, report: &mut Report) -> laravel::Result<()> {
    let old = db::query!(
        source.connection,
        "SELECT id, short, `long`, created_at, updated_at FROM locations ORDER BY id"
    )
    .select_as::<OldLocation>()
    .await?;
    let rows: Vec<_> = old
        .iter()
        .map(|location| {
            row!(Location {
                id: location.id,
                short: location.short.clone(),
                long: location.long.clone(),
                created_at: or_now(location.created_at),
                updated_at: or_now(location.updated_at),
            })
        })
        .collect();
    for chunk in chunks(rows) {
        Location::insert(chunk).await?;
    }
    report.count("locations", old.len());

    Ok(())
}

async fn nodes(source: &Source, report: &mut Report) -> laravel::Result<()> {
    let old = db::query!(
        source.connection,
        "SELECT id, uuid, public, name, description, location_id, fqdn, scheme, behind_proxy, maintenance_mode, \
         memory, memory_overallocate, disk, disk_overallocate, upload_size, daemon_token_id, daemon_token, \
         daemonListen, daemonSFTP, daemonBase, created_at, updated_at FROM nodes ORDER BY id"
    )
    .select_as::<OldNode>()
    .await?;

    let mut rows = Vec::with_capacity(old.len());
    for node in &old {
        let what = || format!("token of node {}", node.name);
        // Wings authenticates with this token, so a node without it can't be copied.
        let token = source
            .decrypt(&node.daemon_token, what)?
            .ok_or_else(|| laravel::Error::msg(format!("Node {} has no token.", node.name)))?;
        rows.push(row!(Node {
            id: node.id,
            uuid: parse_uuid(&node.uuid, || format!("node {}", node.name))?,
            location_id: node.location_id,
            name: node.name.clone(),
            description: node.description.clone(),
            public: node.public,
            fqdn: node.fqdn.clone(),
            scheme: if node.scheme.eq_ignore_ascii_case("https") {
                Scheme::Https
            } else {
                Scheme::Http
            },
            behind_proxy: node.behind_proxy,
            maintenance_mode: node.maintenance_mode,
            memory: node.memory,
            memory_overallocate: node.memory_overallocate,
            disk: node.disk,
            disk_overallocate: node.disk_overallocate,
            upload_size: node.upload_size as i32,
            daemon_token_id: node.daemon_token_id.clone(),
            daemon_token: token,
            daemon_listen: i32::from(node.daemon_listen),
            daemon_sftp: i32::from(node.daemon_sftp),
            daemon_base: node.daemon_base.clone(),
            created_at: or_now(node.created_at),
            updated_at: or_now(node.updated_at),
        }));
    }
    for chunk in chunks(rows) {
        Node::insert(chunk).await?;
    }
    report.count("nodes", old.len());

    Ok(())
}

/// Copied without their servers, which don't exist yet; the servers claim theirs.
async fn allocations(source: &Source, report: &mut Report) -> laravel::Result<()> {
    let old = db::query!(
        source.connection,
        "SELECT id, node_id, ip, ip_alias, port, notes, created_at, updated_at FROM allocations ORDER BY id"
    )
    .select_as::<OldAllocation>()
    .await?;

    let mut rows = Vec::with_capacity(old.len());
    for allocation in &old {
        let ip: IpAddr = allocation.ip.trim().parse().map_err(|_| {
            laravel::Error::msg(format!(
                "Allocation {} has an IP address this panel doesn't take: {}",
                allocation.id, allocation.ip
            ))
        })?;
        rows.push(row!(Allocation {
            id: allocation.id,
            node_id: allocation.node_id,
            ip: ip,
            ip_alias: allocation.ip_alias.clone().filter(|alias| !alias.trim().is_empty()),
            port: allocation.port as i32,
            server_id: None::<u64>,
            notes: allocation.notes.clone(),
            created_at: or_now(allocation.created_at),
            updated_at: or_now(allocation.updated_at),
        }));
    }
    for chunk in chunks(rows) {
        Allocation::insert(chunk).await?;
    }
    report.count("allocations", old.len());

    Ok(())
}

async fn mounts(source: &Source, report: &mut Report) -> laravel::Result<()> {
    let old = db::query!(
        source.connection,
        "SELECT id, uuid, name, description, source, target, read_only, user_mountable FROM mounts ORDER BY id"
    )
    .select_as::<OldMount>()
    .await?;

    let mut rows = Vec::with_capacity(old.len());
    for mount in &old {
        rows.push(row!(Mount {
            id: mount.id,
            uuid: parse_uuid(&mount.uuid, || format!("mount {}", mount.name))?,
            name: mount.name.clone(),
            description: mount.description.clone(),
            source: mount.source.clone(),
            target: mount.target.clone(),
            read_only: mount.read_only,
            user_mountable: mount.user_mountable,
        }));
    }
    for chunk in chunks(rows) {
        Mount::insert(chunk).await?;
    }
    report.count("mounts", old.len());

    let nodes = db::query!(
        source.connection,
        "SELECT node_id AS `left`, mount_id AS `right` FROM mount_node"
    )
    .select_as::<Pivot>()
    .await?;
    for chunk in chunks(nodes) {
        db::query!("INSERT INTO mount_node (node_id, mount_id) VALUES {...chunk(left, right)}")
            .insert()
            .await?;
    }

    Ok(())
}
