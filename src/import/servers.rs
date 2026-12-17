//! Servers and everything on them: allocations, variables, mounts, subusers, backups, schedules and databases.

use laravel::db::{self, Json};
use laravel::model::row;
use laravel::time::Timestamp;

use super::nodes::Pivot;
use super::users::parse_uuid;
use super::{Report, Source, chunks, json, or_now};
use crate::models::{
    Backup, BackupDisk, Database, DatabaseHost, Schedule, Server, ServerStatus, ServerVariable, Subuser, Task,
    TaskAction,
};
use crate::permissions::Permission;

#[derive(db::FromRow)]
struct OldServer {
    id: u64,
    external_id: Option<String>,
    uuid: String,
    #[db(rename = "uuidShort")]
    short_id: String,
    node_id: u64,
    name: String,
    description: String,
    status: Option<String>,
    skip_scripts: bool,
    owner_id: u64,
    memory: u64,
    swap: i64,
    disk: u64,
    io: u32,
    cpu: u32,
    threads: Option<String>,
    oom_disabled: bool,
    allocation_id: u64,
    egg_id: u64,
    startup: String,
    image: String,
    allocation_limit: Option<u32>,
    database_limit: Option<u32>,
    backup_limit: u32,
    installed_at: Option<Timestamp>,
    created_at: Option<Timestamp>,
    updated_at: Option<Timestamp>,
}

#[derive(db::FromRow)]
struct OldVariable {
    id: u64,
    server_id: u64,
    variable_id: u64,
    variable_value: String,
    created_at: Option<Timestamp>,
    updated_at: Option<Timestamp>,
}

#[derive(db::FromRow)]
struct OldSubuser {
    id: u64,
    user_id: u64,
    server_id: u64,
    permissions: Option<String>,
    created_at: Option<Timestamp>,
    updated_at: Option<Timestamp>,
}

#[derive(db::FromRow)]
struct OldBackup {
    id: u64,
    server_id: u64,
    uuid: String,
    upload_id: Option<String>,
    is_successful: bool,
    is_locked: bool,
    name: String,
    ignored_files: String,
    disk: String,
    checksum: Option<String>,
    bytes: i64,
    completed_at: Option<Timestamp>,
    created_at: Option<Timestamp>,
    updated_at: Option<Timestamp>,
}

#[derive(db::FromRow)]
struct OldSchedule {
    id: u64,
    server_id: u64,
    name: String,
    cron_day_of_week: String,
    cron_month: String,
    cron_day_of_month: String,
    cron_hour: String,
    cron_minute: String,
    is_active: bool,
    only_when_online: bool,
    last_run_at: Option<Timestamp>,
    next_run_at: Option<Timestamp>,
    created_at: Option<Timestamp>,
    updated_at: Option<Timestamp>,
}

#[derive(db::FromRow)]
struct OldTask {
    id: u64,
    schedule_id: u64,
    sequence_id: u32,
    action: String,
    payload: String,
    time_offset: u32,
    continue_on_failure: bool,
    created_at: Option<Timestamp>,
    updated_at: Option<Timestamp>,
}

#[derive(db::FromRow)]
struct OldDatabaseHost {
    id: u64,
    name: String,
    host: String,
    port: u32,
    username: String,
    password: String,
    node_id: Option<u64>,
    created_at: Option<Timestamp>,
    updated_at: Option<Timestamp>,
}

#[derive(db::FromRow)]
struct OldDatabase {
    id: u64,
    server_id: u64,
    database_host_id: u64,
    database: String,
    username: String,
    remote: String,
    password: String,
    max_connections: Option<i32>,
    created_at: Option<Timestamp>,
    updated_at: Option<Timestamp>,
}

pub async fn import(source: &Source, report: &mut Report) -> laravel::Result<()> {
    servers(source, report).await?;
    variables(source, report).await?;
    subusers(source, report).await?;
    backups(source, report).await?;
    schedules(source, report).await?;
    databases(source, report).await
}

async fn servers(source: &Source, report: &mut Report) -> laravel::Result<()> {
    let old = db::query!(
        source.connection,
        "SELECT id, external_id, uuid, uuidShort, node_id, name, description, status, skip_scripts, owner_id, \
         memory, swap, disk, io, cpu, threads, oom_disabled, allocation_id, egg_id, startup, image, \
         allocation_limit, database_limit, backup_limit, installed_at, created_at, updated_at FROM servers ORDER BY id"
    )
    .select_as::<OldServer>()
    .await?;

    let mut rows = Vec::with_capacity(old.len());
    for server in &old {
        let status = server
            .status
            .as_deref()
            .and_then(|status| serde_json::from_value::<ServerStatus>(status.into()).ok());
        rows.push(row!(Server {
            id: server.id,
            uuid: parse_uuid(&server.uuid, || format!("server {}", server.name))?,
            short_id: server.short_id.clone(),
            external_id: server.external_id.clone(),
            node_id: server.node_id,
            owner_id: server.owner_id,
            egg_id: server.egg_id,
            allocation_id: server.allocation_id,
            name: server.name.clone(),
            description: server.description.clone(),
            status: status,
            skip_scripts: server.skip_scripts,
            memory: server.memory,
            swap: server.swap,
            disk: server.disk,
            io: server.io as i32,
            cpu: server.cpu as i32,
            threads: server.threads.clone().filter(|threads| !threads.trim().is_empty()),
            oom_disabled: server.oom_disabled,
            startup: server.startup.clone(),
            image: server.image.clone(),
            // The old panel let users go up to these, and a missing limit counted as none.
            allocation_limit: server.allocation_limit.unwrap_or(0) as i32,
            database_limit: server.database_limit.unwrap_or(0) as i32,
            backup_limit: server.backup_limit as i32,
            installed_at: server.installed_at,
            created_at: or_now(server.created_at),
            updated_at: or_now(server.updated_at),
        }));
    }
    for chunk in chunks(rows) {
        Server::insert(chunk).await?;
    }
    report.count("servers", old.len());

    let held = db::query!(
        source.connection,
        "SELECT id AS `left`, server_id AS `right` FROM allocations WHERE server_id IS NOT NULL"
    )
    .select_as::<Pivot>()
    .await?;
    for chunk in chunks(held) {
        db::query!(
            "UPDATE allocations SET server_id = held.server_id \
             FROM (VALUES {...chunk(left, right)}) AS held (id, server_id) WHERE allocations.id = held.id"
        )
        .update()
        .await?;
    }

    let mounts = db::query!(
        source.connection,
        "SELECT server_id AS `left`, mount_id AS `right` FROM mount_server"
    )
    .select_as::<Pivot>()
    .await?;
    for chunk in chunks(mounts) {
        db::query!("INSERT INTO mount_server (server_id, mount_id) VALUES {...chunk(left, right)}")
            .insert()
            .await?;
    }

    let moving = db::query!(
        source.connection,
        "SELECT COUNT(*) FROM server_transfers WHERE successful IS NULL AND archived = 0"
    )
    .scalar::<i64>()
    .await?
    .unwrap_or(0);
    if moving > 0 {
        report.note(format!(
            "{moving} servers were being moved to another node. They're copied as they were before the move, on \
             their old node; move them again once Wings is pointed at this panel."
        ));
    }

    Ok(())
}

async fn variables(source: &Source, report: &mut Report) -> laravel::Result<()> {
    let old = db::query!(
        source.connection,
        "SELECT id, server_id, variable_id, variable_value, created_at, updated_at FROM server_variables \
         WHERE server_id IS NOT NULL ORDER BY id"
    )
    .select_as::<OldVariable>()
    .await?;
    let rows: Vec<_> = old
        .iter()
        .map(|variable| {
            row!(ServerVariable {
                id: variable.id,
                server_id: variable.server_id,
                variable_id: variable.variable_id,
                value: variable.variable_value.clone(),
                created_at: or_now(variable.created_at),
                updated_at: or_now(variable.updated_at),
            })
        })
        .collect();
    for chunk in chunks(rows) {
        ServerVariable::insert(chunk).await?;
    }
    report.count("server variables", old.len());

    Ok(())
}

async fn subusers(source: &Source, report: &mut Report) -> laravel::Result<()> {
    let old = db::query!(
        source.connection,
        "SELECT id, user_id, server_id, permissions, created_at, updated_at FROM subusers ORDER BY id"
    )
    .select_as::<OldSubuser>()
    .await?;

    let mut rows = Vec::with_capacity(old.len());
    for subuser in &old {
        let keys: Vec<String> = match subuser.permissions.as_deref() {
            Some(text) if !text.trim().is_empty() => {
                json::<Option<Vec<String>>>(text, || format!("permissions of subuser {}", subuser.id))?
                    .unwrap_or_default()
            }
            _ => Vec::new(),
        };
        // Keys this panel doesn't know, like the old `control.*` wildcard, are dropped.
        let permissions: Vec<Permission> = keys
            .into_iter()
            .filter_map(|key| serde_json::from_value(key.into()).ok())
            .collect();
        rows.push(row!(Subuser {
            id: subuser.id,
            user_id: subuser.user_id,
            server_id: subuser.server_id,
            permissions: Json(permissions),
            created_at: or_now(subuser.created_at),
            updated_at: or_now(subuser.updated_at),
        }));
    }
    for chunk in chunks(rows) {
        Subuser::insert(chunk).await?;
    }
    report.count("subusers", old.len());

    Ok(())
}

async fn backups(source: &Source, report: &mut Report) -> laravel::Result<()> {
    let old = db::query!(
        source.connection,
        "SELECT id, server_id, uuid, upload_id, is_successful, is_locked, name, ignored_files, disk, checksum, \
         bytes, completed_at, created_at, updated_at FROM backups WHERE deleted_at IS NULL ORDER BY id"
    )
    .select_as::<OldBackup>()
    .await?;

    let mut rows = Vec::with_capacity(old.len());
    for backup in &old {
        // Stored as a JSON list; very old backups kept one pattern per line.
        let ignored_files = serde_json::from_str::<Option<Vec<String>>>(&backup.ignored_files)
            .ok()
            .flatten()
            .unwrap_or_else(|| {
                backup
                    .ignored_files
                    .lines()
                    .map(str::trim)
                    .filter(|line| !line.is_empty())
                    .map(str::to_owned)
                    .collect()
            });
        rows.push(row!(Backup {
            id: backup.id,
            server_id: backup.server_id,
            uuid: parse_uuid(&backup.uuid, || format!("backup {}", backup.name))?,
            name: backup.name.clone(),
            ignored_files: Json(ignored_files),
            disk: if backup.disk == "s3" {
                BackupDisk::S3
            } else {
                BackupDisk::Wings
            },
            is_successful: backup.is_successful,
            is_locked: backup.is_locked,
            checksum: backup.checksum.clone(),
            bytes: backup.bytes,
            upload_id: backup.upload_id.clone(),
            completed_at: backup.completed_at,
            created_at: or_now(backup.created_at),
            updated_at: or_now(backup.updated_at),
        }));
    }
    for chunk in chunks(rows) {
        Backup::insert(chunk).await?;
    }
    report.count("backups", old.len());

    Ok(())
}

async fn schedules(source: &Source, report: &mut Report) -> laravel::Result<()> {
    let old = db::query!(
        source.connection,
        "SELECT id, server_id, name, cron_day_of_week, cron_month, cron_day_of_month, cron_hour, cron_minute, \
         is_active, only_when_online, last_run_at, next_run_at, created_at, updated_at FROM schedules ORDER BY id"
    )
    .select_as::<OldSchedule>()
    .await?;
    let rows: Vec<_> = old
        .iter()
        .map(|schedule| {
            row!(Schedule {
                id: schedule.id,
                server_id: schedule.server_id,
                name: schedule.name.clone(),
                cron_minute: schedule.cron_minute.clone(),
                cron_hour: schedule.cron_hour.clone(),
                cron_day_of_month: schedule.cron_day_of_month.clone(),
                cron_month: schedule.cron_month.clone(),
                cron_day_of_week: schedule.cron_day_of_week.clone(),
                is_active: schedule.is_active,
                // A run the old panel was in the middle of doesn't carry over.
                is_processing: false,
                only_when_online: schedule.only_when_online,
                last_run_at: schedule.last_run_at,
                next_run_at: schedule.next_run_at,
                created_at: or_now(schedule.created_at),
                updated_at: or_now(schedule.updated_at),
            })
        })
        .collect();
    for chunk in chunks(rows) {
        Schedule::insert(chunk).await?;
    }
    report.count("schedules", old.len());

    let old = db::query!(
        source.connection,
        "SELECT id, schedule_id, sequence_id, action, payload, time_offset, continue_on_failure, created_at, \
         updated_at FROM tasks ORDER BY id"
    )
    .select_as::<OldTask>()
    .await?;
    let mut rows = Vec::with_capacity(old.len());
    let mut skipped = 0;
    for task in &old {
        let Ok(action) = serde_json::from_value::<TaskAction>(task.action.clone().into()) else {
            skipped += 1;
            continue;
        };
        rows.push(row!(Task {
            id: task.id,
            schedule_id: task.schedule_id,
            sequence_id: task.sequence_id as i32,
            action: action,
            payload: task.payload.clone(),
            time_offset: task.time_offset as i32,
            is_queued: false,
            continue_on_failure: task.continue_on_failure,
            created_at: or_now(task.created_at),
            updated_at: or_now(task.updated_at),
        }));
    }
    for chunk in chunks(rows) {
        Task::insert(chunk).await?;
    }
    report.count("tasks", old.len() - skipped);
    if skipped > 0 {
        report.note(format!(
            "{skipped} tasks with an action this panel doesn't have weren't copied."
        ));
    }

    Ok(())
}

async fn databases(source: &Source, report: &mut Report) -> laravel::Result<()> {
    let old = db::query!(
        source.connection,
        "SELECT id, name, host, port, username, password, node_id, created_at, updated_at FROM database_hosts \
         ORDER BY id"
    )
    .select_as::<OldDatabaseHost>()
    .await?;
    let mut rows = Vec::with_capacity(old.len());
    for host in &old {
        let password = source.decrypt(&host.password, || format!("password of database host {}", host.name))?;
        rows.push(row!(DatabaseHost {
            id: host.id,
            name: host.name.clone(),
            host: host.host.clone(),
            port: host.port as i32,
            username: host.username.clone(),
            password: password.unwrap_or_default(),
            node_id: host.node_id,
            created_at: or_now(host.created_at),
            updated_at: or_now(host.updated_at),
        }));
    }
    for chunk in chunks(rows) {
        DatabaseHost::insert(chunk).await?;
    }
    report.count("database hosts", old.len());

    let old = db::query!(
        source.connection,
        "SELECT id, server_id, database_host_id, `database`, username, remote, password, max_connections, \
         created_at, updated_at FROM `databases` ORDER BY id"
    )
    .select_as::<OldDatabase>()
    .await?;
    let mut rows = Vec::with_capacity(old.len());
    for database in &old {
        let password = source.decrypt(&database.password, || {
            format!("password of database {}", database.database)
        })?;
        rows.push(row!(Database {
            id: database.id,
            server_id: database.server_id,
            database_host_id: database.database_host_id,
            database: database.database.clone(),
            username: database.username.clone(),
            remote: database.remote.clone(),
            password: password.unwrap_or_default(),
            max_connections: database.max_connections.filter(|max| *max > 0),
            created_at: or_now(database.created_at),
            updated_at: or_now(database.updated_at),
        }));
    }
    for chunk in chunks(rows) {
        Database::insert(chunk).await?;
    }
    report.count("databases", old.len());

    Ok(())
}
