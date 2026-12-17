//! Replays the old panel's recorded `/api/application` responses against this one.
//!
//! The fixtures in `tests/fixtures/application-api` are the PHP panel's own snapshots
//! (`tests/Fixtures/api/application` there), made against the dataset its `ApiFixtureWorld` seeds. `world()`
//! seeds the same rows here, so every recorded GET must come back with the same body, apart from the few
//! places [`expected`] lists where this panel knowingly differs.

use std::fs;
use std::path::Path;

use app::models::{
    Access, Allocation, ApiKey, Database, DatabaseHost, DockerImage, Egg, EggVariable, KeyKind, Location, Node, Scheme,
    Scopes, Server, ServerStatus, ServerTransfer, ServerVariable, Subuser, Tag, User,
};
use laravel::db::{self, Json};
use laravel::hash::PasswordHash;
use laravel::http::client;
use laravel::mail;
use laravel::model::row;
use laravel::str::Uuid;
use laravel::testing::prelude::*;
use laravel::time::Timestamp;
use serde_json::{Value, json};

const CREATED: &str = "2026-01-02T03:04:05Z";
const UPDATED: &str = "2026-02-03T04:05:06Z";

fn created() -> Timestamp {
    CREATED.parse().unwrap()
}

fn updated() -> Timestamp {
    UPDATED.parse().unwrap()
}

fn uuid(text: &str) -> Uuid {
    text.parse().unwrap()
}

/// The token of the old world's key with this ID, as `ApiFixtureWorld::applicationKey` made it.
fn token(id: u64) -> String {
    let identifier = if id == 1 {
        "ptla_snapshot001".to_owned()
    } else {
        format!("ptla_acl{id:08}")
    };
    format!("{identifier}snapshot-token-{id:017}")
}

async fn key(id: u64, admin: u64, scopes: Scopes) -> laravel::Result<()> {
    let token = token(id);
    let (identifier, secret) = token.split_at(16);
    ApiKey::insert(vec![row!(ApiKey {
        id: id,
        user_id: admin,
        kind: KeyKind::Application,
        identifier: identifier.to_owned(),
        token_hash: app::models::hash_api_key_secret(secret),
        description: "Snapshot".to_owned(),
        allowed_ips: Json(Vec::<String>::new()),
        scopes: Json(scopes),
        created_at: created(),
        updated_at: updated(),
    })])
    .await?;

    Ok(())
}

async fn world() -> laravel::Result<()> {
    let users = [
        (
            1,
            "00000000-0000-4000-8000-000000000001",
            None,
            "admin",
            "admin@example.test",
            "Ada Admin",
            true,
            false,
        ),
        (
            2,
            "00000000-0000-4000-8000-000000000002",
            Some("ext-owner"),
            "owner",
            "owner@example.test",
            "Olive Owner",
            false,
            false,
        ),
        (
            3,
            "00000000-0000-4000-8000-000000000003",
            None,
            "helper",
            "helper@example.test",
            "Hal Helper",
            false,
            false,
        ),
        (
            4,
            "00000000-0000-4000-8000-000000000004",
            None,
            "limited",
            "limited@example.test",
            "Lim Ited",
            false,
            false,
        ),
        (
            5,
            "00000000-0000-4000-8000-000000000005",
            Some("ext-spare"),
            "spare",
            "Spare.User@Example.test",
            "Spare User",
            false,
            true,
        ),
    ];
    User::insert(
        users
            .into_iter()
            .map(|(id, user_uuid, external_id, username, email, name, admin, totp)| {
                row!(User {
                    id: id,
                    uuid: uuid(user_uuid),
                    external_id: external_id.map(str::to_owned),
                    username: username.to_owned(),
                    email: email.to_owned(),
                    name: name.to_owned(),
                    password: PasswordHash::from("$2y$10$snapshotsnapshotsnapshotsnapshotsnapshotsnapshotsnaps"),
                    root_admin: admin,
                    language: "en".to_owned(),
                    totp_enabled_at: totp.then(created),
                    created_at: created(),
                    updated_at: updated(),
                })
            })
            .collect::<Vec<_>>(),
    )
    .await?;

    Location::insert(
        [
            (1, "us-east", Some("US East / Virginia")),
            (2, "eu-west", Some("EU West")),
            (3, "ap-empty", None),
        ]
        .into_iter()
        .map(|(id, short, long)| {
            row!(Location {
                id: id,
                short: short.to_owned(),
                long: long.map(str::to_owned),
                created_at: created(),
                updated_at: updated(),
            })
        })
        .collect::<Vec<_>>(),
    )
    .await?;

    Node::insert(vec![
        row!(Node {
            id: 1,
            uuid: uuid("d0de0001-0000-4000-8000-000000000001"),
            location_id: 1,
            name: "node-alpha".to_owned(),
            description: Some("Primary \"alpha\" node".to_owned()),
            public: true,
            fqdn: "alpha.example.test".to_owned(),
            scheme: Scheme::Https,
            behind_proxy: false,
            maintenance_mode: false,
            memory: 8192,
            memory_overallocate: 0,
            disk: 102_400,
            disk_overallocate: -1,
            upload_size: 100,
            daemon_token_id: "alphatokenid0001".to_owned(),
            daemon_token: "a".repeat(64),
            daemon_listen: 8080,
            daemon_sftp: 2022,
            daemon_base: "/var/lib/pterodactyl/volumes".to_owned(),
            created_at: created(),
            updated_at: updated(),
        }),
        row!(Node {
            id: 2,
            uuid: uuid("d0de0002-0000-4000-8000-000000000002"),
            location_id: 2,
            name: "node-beta".to_owned(),
            description: None,
            public: false,
            fqdn: "beta.example.test".to_owned(),
            scheme: Scheme::Http,
            behind_proxy: true,
            maintenance_mode: true,
            memory: 4096,
            memory_overallocate: 10,
            disk: 51_200,
            disk_overallocate: 0,
            upload_size: 256,
            daemon_token_id: "betatokenid00002".to_owned(),
            daemon_token: "b".repeat(64),
            daemon_listen: 8443,
            daemon_sftp: 2222,
            daemon_base: "/srv/daemon-data".to_owned(),
            created_at: created(),
            updated_at: updated(),
        }),
    ])
    .await?;

    let allocations = [
        (
            1,
            1,
            "192.0.2.10",
            Some("play.example.test"),
            25565,
            Some("Primary <game> port"),
            Some(1),
        ),
        (2, 1, "192.0.2.10", None, 25566, Some("Query/RCON"), Some(1)),
        (3, 1, "192.0.2.10", None, 25567, None, Some(2)),
        (4, 1, "192.0.2.10", None, 25568, None, None),
        (5, 1, "192.0.2.11", None, 25565, None, None),
        (6, 1, "192.0.2.11", Some("spare.example.test"), 25566, None, None),
        (7, 2, "198.51.100.20", None, 30000, None, None),
        (8, 2, "198.51.100.20", None, 30001, None, Some(3)),
    ];
    Allocation::insert(
        allocations
            .into_iter()
            .map(|(id, node, ip, alias, port, notes, _)| {
                row!(Allocation {
                    id: id,
                    node_id: node,
                    ip: ip.parse::<std::net::IpAddr>().unwrap(),
                    ip_alias: alias.map(str::to_owned),
                    port: port,
                    server_id: None::<u64>,
                    notes: notes.map(str::to_owned),
                    created_at: created(),
                    updated_at: updated(),
                })
            })
            .collect::<Vec<_>>(),
    )
    .await?;

    DatabaseHost::insert(vec![
        row!(DatabaseHost {
            id: 1,
            name: "primary-db".to_owned(),
            host: "10.0.0.5".to_owned(),
            port: 3306,
            username: "pterodactyl".to_owned(),
            password: "secret".to_owned(),
            node_id: Some(1),
            created_at: created(),
            updated_at: updated(),
        }),
        row!(DatabaseHost {
            id: 2,
            name: "empty-host".to_owned(),
            host: "db2.example.test".to_owned(),
            port: 3307,
            username: "admin".to_owned(),
            password: "secret".to_owned(),
            node_id: None,
            created_at: created(),
            updated_at: updated(),
        }),
    ])
    .await?;

    // The old panel gave `minecraft` a fixed name and color whatever was stored; these are what it showed.
    let tags = [
        (1, "Minecraft", "minecraft", Some("#5B8731"), Some(1)),
        (2, "Premium", "premium", Some("#ffaa00"), None),
        (3, "Reserved", "reserved", None, None),
        (4, "Unused", "unused", Some("#000000"), Some(7)),
    ];
    Tag::insert(
        tags.into_iter()
            .map(|(id, name, slug, color, nest)| {
                row!(Tag {
                    id: id,
                    name: name.to_owned(),
                    slug: slug.to_owned(),
                    color: color.map(str::to_owned),
                    legacy_nest_id: nest,
                    created_at: created(),
                    updated_at: updated(),
                })
            })
            .collect::<Vec<_>>(),
    )
    .await?;

    let image = |name: &str, image: &str| DockerImage {
        name: name.to_owned(),
        image: image.to_owned(),
    };
    Egg::insert(vec![
        row!(Egg {
            id: 1,
            uuid: uuid("e9900001-0000-4000-8000-000000000001"),
            author: "support@example.test".to_owned(),
            name: "Paper".to_owned(),
            description: Some("High performance Minecraft server.".to_owned()),
            features: Json(vec!["eula".to_owned(), "java_version".to_owned()]),
            docker_images: Json(vec![
                image("Java 21", "ghcr.io/pterodactyl/yolks:java_21"),
                image("Java 17", "ghcr.io/pterodactyl/yolks:java_17"),
            ]),
            file_denylist: Json(Vec::new()),
            update_url: None,
            startup: "java -Xms128M -Xmx{{SERVER_MEMORY}}M -jar {{SERVER_JARFILE}}".to_owned(),
            config_files: json!({"server.properties": {"parser": "properties", "find": {"server-ip": "0.0.0.0", "server-port": "{{server.build.default.port}}"}}}),
            config_startup: json!({"done": ")! For help, type "}),
            config_logs: json!({}),
            config_stop: Some("stop".to_owned()),
            script_install: Some("#!/bin/ash\necho \"installing\"".to_owned()),
            script_entry: "ash".to_owned(),
            script_container: "ghcr.io/pterodactyl/installers:alpine".to_owned(),
            script_is_privileged: true,
            force_outgoing_ip: false,
            created_at: created(),
            updated_at: updated(),
        }),
        row!(Egg {
            id: 2,
            uuid: uuid("e9900002-0000-4000-8000-000000000002"),
            author: "support@example.test".to_owned(),
            name: "Paper Child".to_owned(),
            description: None,
            features: Json(Vec::new()),
            docker_images: Json(vec![image("Java 21", "ghcr.io/pterodactyl/yolks:java_21")]),
            file_denylist: Json(vec!["*.secret".to_owned(), "config/private.yml".to_owned()]),
            update_url: None,
            startup: "java -jar {{SERVER_JARFILE}}".to_owned(),
            config_files: Value::Null,
            config_startup: Value::Null,
            config_logs: Value::Null,
            config_stop: None,
            script_install: None,
            script_entry: "ash".to_owned(),
            script_container: "alpine:3.4".to_owned(),
            script_is_privileged: false,
            force_outgoing_ip: true,
            created_at: created(),
            updated_at: updated(),
        }),
        row!(Egg {
            id: 3,
            uuid: uuid("e9900003-0000-4000-8000-000000000003"),
            author: "empty@example.test".to_owned(),
            name: "Empty Egg".to_owned(),
            description: Some(String::new()),
            features: Json(Vec::new()),
            docker_images: Json(Vec::new()),
            file_denylist: Json(Vec::new()),
            update_url: None,
            startup: "./start.sh".to_owned(),
            config_files: json!([]),
            config_startup: json!({}),
            config_logs: json!([]),
            config_stop: Some("^C".to_owned()),
            script_install: Some(String::new()),
            script_entry: "sh".to_owned(),
            script_container: "alpine:3.4".to_owned(),
            script_is_privileged: true,
            force_outgoing_ip: false,
            created_at: created(),
            updated_at: updated(),
        }),
    ])
    .await?;

    let variables = [
        (
            1,
            1,
            "Server Jar File",
            "The name of the server jarfile to run.",
            "SERVER_JARFILE",
            "server.jar",
            true,
            true,
            r"required|regex:/^([\w\d._-]+)(\.jar)$/",
            1,
        ),
        (
            2,
            1,
            "Build Number",
            "The build to download, or \"latest\".",
            "BUILD_NUMBER",
            "latest",
            true,
            false,
            "required|string|max:20",
            2,
        ),
        (
            3,
            1,
            "Hidden Token",
            "Never shown to clients.",
            "HIDDEN_TOKEN",
            "secret",
            false,
            false,
            "nullable|string",
            3,
        ),
        (
            4,
            2,
            "Server Jar File",
            "The jar the child egg runs.",
            "SERVER_JARFILE",
            "child.jar",
            true,
            true,
            "required|string",
            1,
        ),
    ];
    EggVariable::insert(
        variables
            .into_iter()
            .map(
                |(id, egg, name, description, env, default, viewable, editable, rules, sort)| {
                    row!(EggVariable {
                        id: id,
                        egg_id: egg,
                        name: name.to_owned(),
                        description: description.to_owned(),
                        env_variable: env.to_owned(),
                        default_value: default.to_owned(),
                        user_viewable: viewable,
                        user_editable: editable,
                        rules: rules.to_owned(),
                        sort_order: sort,
                        created_at: created(),
                        updated_at: updated(),
                    })
                },
            )
            .collect::<Vec<_>>(),
    )
    .await?;
    db::query!("INSERT INTO egg_tag (egg_id, tag_id) VALUES (1, 1), (1, 2), (2, 1)")
        .insert()
        .await?;

    let servers = [
        (
            1,
            Some("ext-survival"),
            "5e7f0001-0000-4000-8000-000000000001",
            1,
            "Survival",
            "Main survival world",
            None,
            false,
            2,
            2048,
            512,
            10240,
            500,
            200,
            Some("0-3"),
            true,
            1,
            1,
            "java -Xms128M -Xmx{{SERVER_MEMORY}}M -jar {{SERVER_JARFILE}}",
            "ghcr.io/pterodactyl/yolks:java_21",
            5,
            5,
            5,
            true,
        ),
        (
            2,
            None,
            "5e7f0002-0000-4000-8000-000000000002",
            1,
            "Creative",
            "",
            Some(ServerStatus::Installing),
            true,
            2,
            1024,
            0,
            5120,
            500,
            0,
            None,
            false,
            3,
            2,
            "java -jar {{SERVER_JARFILE}}",
            "ghcr.io/pterodactyl/yolks:java_17",
            0,
            0,
            0,
            false,
        ),
        (
            3,
            Some("ext-lab"),
            "5e7f0003-0000-4000-8000-000000000003",
            2,
            "Admin Lab",
            "Testing ground",
            None,
            false,
            1,
            512,
            -1,
            1024,
            10,
            50,
            None,
            true,
            8,
            1,
            "java -jar {{SERVER_JARFILE}}",
            "ghcr.io/pterodactyl/yolks:java_21",
            1,
            1,
            1,
            true,
        ),
    ];
    Server::insert(
        servers
            .into_iter()
            .map(
                |(
                    id,
                    external_id,
                    server_uuid,
                    node,
                    name,
                    description,
                    status,
                    skip_scripts,
                    owner,
                    memory,
                    swap,
                    disk,
                    io,
                    cpu,
                    threads,
                    oom_disabled,
                    allocation,
                    egg,
                    startup,
                    image,
                    allocations,
                    databases,
                    backups,
                    installed,
                )| {
                    row!(Server {
                        id: id,
                        uuid: uuid(server_uuid),
                        short_id: server_uuid[..8].to_owned(),
                        external_id: external_id.map(str::to_owned),
                        node_id: node,
                        owner_id: owner,
                        egg_id: egg,
                        allocation_id: allocation,
                        name: name.to_owned(),
                        description: description.to_owned(),
                        status: status,
                        skip_scripts: skip_scripts,
                        memory: memory,
                        swap: swap,
                        disk: disk,
                        io: io,
                        cpu: cpu,
                        threads: threads.map(str::to_owned),
                        oom_disabled: oom_disabled,
                        startup: startup.to_owned(),
                        image: image.to_owned(),
                        allocation_limit: allocations,
                        database_limit: databases,
                        backup_limit: backups,
                        installed_at: installed.then(created),
                        created_at: created(),
                        updated_at: updated(),
                    })
                },
            )
            .collect::<Vec<_>>(),
    )
    .await?;

    // Servers and their allocations point at each other, so allocations are claimed once both exist.
    for (id, _, _, _, _, _, server) in allocations {
        if let Some(server) = server {
            db::query!("UPDATE allocations SET server_id = {server} WHERE id = {id}")
                .update()
                .await?;
        }
    }

    ServerVariable::insert(
        [
            (1, 1, 1, "paper.jar"),
            (2, 1, 3, "hidden-value"),
            (3, 2, 4, "child.jar"),
        ]
        .into_iter()
        .map(|(id, server, variable, value)| {
            row!(ServerVariable {
                id: id,
                server_id: server,
                variable_id: variable,
                value: value.to_owned(),
                created_at: created(),
                updated_at: updated(),
            })
        })
        .collect::<Vec<_>>(),
    )
    .await?;

    let permissions = |names: &[&str]| Json(serde_json::from_value(json!(names)).unwrap());
    Subuser::insert(vec![
        row!(Subuser {
            id: 1,
            user_id: 3,
            server_id: 1,
            permissions: permissions(&[
                "websocket.connect",
                "control.console",
                "control.start",
                "allocation.read",
                "startup.read",
                "user.read",
                "database.read",
                "database.view_password",
                "backup.read",
                "schedule.read",
                "activity.read",
                "file.read",
            ]),
            created_at: created(),
            updated_at: updated(),
        }),
        row!(Subuser {
            id: 2,
            user_id: 4,
            server_id: 1,
            permissions: permissions(&[
                "websocket.connect",
                "control.console",
                "database.read",
                "database.create",
                "database.update",
                "backup.read",
                "schedule.read",
                "activity.read",
                "file.read",
            ]),
            created_at: created(),
            updated_at: updated(),
        }),
    ])
    .await?;

    ServerTransfer::insert(vec![row!(ServerTransfer {
        id: 1,
        server_id: 2,
        old_node_id: 1,
        new_node_id: 2,
        old_allocation_id: 3,
        new_allocation_id: 7,
        successful: None,
        created_at: created(),
        updated_at: updated(),
    })])
    .await?;

    let databases = [
        (1, 1, "s1_main", "u1_mainuser", "%", "Main-Pa$$word/1", Some(10)),
        (2, 1, "s1_logs", "u1_logsuser", "10.0.0.%", "Logs-Pa$$word\\2", Some(0)),
        (3, 3, "s3_lab", "u3_labuser", "%", "Lab-\"Pa$$word\"", None),
    ];
    Database::insert(
        databases
            .into_iter()
            .map(|(id, server, name, username, remote, password, connections)| {
                row!(Database {
                    id: id,
                    server_id: server,
                    database_host_id: 1,
                    database: name.to_owned(),
                    username: username.to_owned(),
                    remote: remote.to_owned(),
                    password: password.to_owned(),
                    max_connections: connections,
                    created_at: created(),
                    updated_at: updated(),
                })
            })
            .collect::<Vec<_>>(),
    )
    .await?;

    Ok(())
}

/// Each fixture file and the key its requests were made with: full access, or everything but one resource.
fn scopes_for(file: &str) -> (u64, Scopes) {
    let Some(resource) = file.strip_prefix("acl/without-") else {
        return (1, Scopes::full());
    };
    let mut scopes = Scopes::full();
    let (id, access) = match resource {
        "allocations" => (2, &mut scopes.allocations),
        "database-hosts" => (3, &mut scopes.database_hosts),
        "eggs" => (4, &mut scopes.eggs),
        "locations" => (5, &mut scopes.locations),
        "nodes" => (6, &mut scopes.nodes),
        "server-databases" => (7, &mut scopes.server_databases),
        "servers" => (8, &mut scopes.servers),
        "users" => (9, &mut scopes.users),
        other => panic!("no scope for {other}"),
    };
    *access = Access::None;
    (id, scopes)
}

/// Requests whose answer depends on what this panel doesn't have: tags on nodes, which the old panel matched
/// against an egg's tags to place servers.
const SKIPPED: &[&str] = &["GET /api/application/nodes/deployable?memory=128&disk=128&egg=3"];

/// The recorded body, with the few things this panel knowingly does differently.
fn expected(mut body: Value) -> Value {
    adjust(&mut body, None);
    body
}

fn adjust(value: &mut Value, object: Option<&str>) {
    // Validation errors here don't name the rule that failed.
    if let Some(meta) = value.get_mut("meta").and_then(Value::as_object_mut) {
        meta.remove("rule");
    }
    match value {
        Value::Array(items) => items.iter_mut().for_each(|item| adjust(item, object)),
        Value::Object(map) => {
            let object = map
                .get("object")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or(object.map(str::to_owned));
            if let Some(attributes) = map.get_mut("attributes").and_then(Value::as_object_mut) {
                // These columns can't be empty here: a server's allocation limit is a number, every variable has
                // a place in the order, and an egg's denylist is a list.
                for (section, key) in [
                    ("feature_limits", "allocations"),
                    ("environment", "P_SERVER_ALLOCATION_LIMIT"),
                ] {
                    let parent = if section == "environment" {
                        attributes
                            .get_mut("container")
                            .and_then(|container| container.get_mut("environment"))
                    } else {
                        attributes.get_mut(section)
                    };
                    if let Some(value) = parent
                        .and_then(|parent| parent.get_mut(key))
                        .filter(|value| value.is_null())
                    {
                        *value = 0.into();
                    }
                }
                if attributes.get("env_variable") == Some(&json!("HIDDEN_TOKEN")) && attributes["sort_order"].is_null()
                {
                    attributes.insert("sort_order".into(), 3.into());
                }
                if let Some(config) = attributes.get_mut("config").and_then(Value::as_object_mut)
                    && config.get("file_denylist") == Some(&Value::Null)
                {
                    config.insert("file_denylist".into(), json!([]));
                }
                match object.as_deref() {
                    // Tags here are plain labels; none are built in.
                    Some("tag") => {
                        attributes.insert("is_predefined".into(), false.into());
                    }
                    // Eggs here are whole: there's nothing they inherit from another.
                    Some("egg") => {
                        for section in ["config", "script"] {
                            if let Some(section) = attributes.get_mut(section).and_then(Value::as_object_mut) {
                                section.insert("extends".into(), Value::Null);
                            }
                        }
                    }
                    _ => {}
                }
                if let Some(relationships) = attributes.get_mut("relationships").and_then(Value::as_object_mut) {
                    for (name, include) in relationships.iter_mut() {
                        let shown = include.get("object").and_then(Value::as_str) != Some("null_resource");
                        match (object.as_deref(), name.as_str()) {
                            // Only eggs carry tags here, so a node's tags, and a tag's nodes, are always empty.
                            (Some("node"), "tags" | "deployment_tags") | (Some("tag"), "nodes") if shown => {
                                *include = json!({ "object": "list", "data": [] });
                            }
                            (Some("egg"), "config" | "script") => {
                                *include = json!({ "object": "null_resource", "attributes": null });
                            }
                            _ => {}
                        }
                    }
                }
            }
            for (key, child) in map.iter_mut() {
                adjust(child, if key == "attributes" { object.as_deref() } else { None });
            }
        }
        _ => {}
    }
}

/// Page links are absolute; compare only their paths and queries.
fn relative_links(value: &mut Value) {
    match value {
        Value::Array(items) => items.iter_mut().for_each(relative_links),
        Value::Object(map) => {
            if let Some(resource) = map.get_mut("meta").and_then(|meta| meta.get_mut("resource"))
                && let Some(text) = resource.as_str()
            {
                *resource = text
                    .find("/api/")
                    .map_or(text, |start| &text[start..])
                    .to_owned()
                    .into();
            }
            if let Some(links) = map.get_mut("links").and_then(Value::as_object_mut) {
                for link in links.values_mut() {
                    if let Some(text) = link.as_str() {
                        let path = text.find("/api/").map_or(text, |start| &text[start..]).to_owned();
                        *link = path.into();
                    }
                }
            }
            map.values_mut().for_each(relative_links);
        }
        _ => {}
    }
}

/// The paths where two bodies differ, for a readable failure.
fn differences(path: &str, expected: &Value, actual: &Value, found: &mut Vec<String>) {
    match (expected, actual) {
        (Value::Object(left), Value::Object(right)) => {
            for (key, value) in left {
                match right.get(key) {
                    Some(other) => differences(&format!("{path}.{key}"), value, other, found),
                    None => found.push(format!("{path}.{key}: missing")),
                }
            }
            for key in right.keys().filter(|key| !left.contains_key(*key)) {
                found.push(format!("{path}.{key}: unexpected"));
            }
        }
        (Value::Array(left), Value::Array(right)) if left.len() == right.len() => {
            for (index, (value, other)) in left.iter().zip(right).enumerate() {
                differences(&format!("{path}.{index}"), value, other, found);
            }
        }
        _ if expected != actual => found.push(format!("{path}: expected {expected}, got {actual}")),
        _ => {}
    }
}

fn fixture_files(directory: &Path, prefix: &str, files: &mut Vec<String>) {
    for entry in fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if path.is_dir() {
            fixture_files(&path, &format!("{prefix}{name}/"), files);
        } else if let Some(stem) = name.strip_suffix(".json") {
            files.push(format!("{prefix}{stem}"));
        }
    }
}

#[laravel::test]
async fn responses_match_the_old_panels(app: Application) -> laravel::Result<()> {
    world().await?;
    let mut files = Vec::new();
    fixture_files(Path::new("tests/fixtures/application-api"), "", &mut files);
    files.sort();
    for file in &files {
        let (id, scopes) = scopes_for(file);
        if ApiKey::find(id).await?.is_none() {
            key(id, 1, scopes).await?;
        }
    }

    let mut failures = Vec::new();
    let mut checked = 0;
    for file in &files {
        let (id, _) = scopes_for(file);
        let text = fs::read_to_string(format!("tests/fixtures/application-api/{file}.json")).unwrap();
        let exchanges: Vec<Value> = serde_json::from_str(&text).unwrap();
        for exchange in exchanges {
            let request = exchange["request"].as_str().unwrap();
            let Some(uri) = request.strip_prefix("GET ") else {
                continue;
            };
            if SKIPPED.contains(&request) {
                continue;
            }
            let response = app.get(uri).token(token(id)).await;
            checked += 1;

            let status = exchange["status"].as_u64().unwrap();
            if u64::from(response.status().as_u16()) != status {
                failures.push(format!(
                    "{file}: {request}\n  status: expected {status}, got {}",
                    response.status()
                ));
                continue;
            }
            let mut want = expected(exchange["body"].clone());
            let mut got = response.json();
            relative_links(&mut want);
            relative_links(&mut got);
            let mut found = Vec::new();
            differences("", &want, &got, &mut found);
            if !found.is_empty() {
                found.truncate(12);
                failures.push(format!("{file}: {request}\n  {}", found.join("\n  ")));
            }
        }
    }

    assert!(
        failures.is_empty(),
        "{} of {checked} responses differ:\n\n{}",
        failures.len(),
        failures.join("\n\n")
    );
    Ok(())
}

/// When the old panel recorded its writes.
const NOW: &str = "2026-03-04T05:06:07Z";

/// The node the old panel's write scenarios send (`applicationWrites()` there).
fn node_body() -> Value {
    json!({
        "name": "node-gamma", "description": "Created through the API", "location_id": 1, "public": true,
        "fqdn": "localhost", "scheme": "https", "behind_proxy": false, "maintenance_mode": false, "memory": 2048,
        "memory_overallocate": 0, "disk": 20480, "disk_overallocate": 0, "upload_size": 100, "daemon_listen": 8080,
        "daemon_sftp": 2022, "daemon_base": "/var/lib/pterodactyl/volumes"
    })
}

fn user_body() -> Value {
    json!({
        "username": "owner", "email": "owner@example.test", "first_name": "Olivia", "last_name": "Owner",
        "language": "en"
    })
}

fn merged(mut body: Value, extra: Value) -> Value {
    body.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    body
}

/// Replays one of the old panel's write fixtures, sending `body`, against a fresh copy of its dataset. Rows the
/// request creates get ids from 1001, as they did there.
async fn replay_write(app: &Application, file: &str, body: Value) -> laravel::Result<()> {
    world().await?;
    key(1, 1, Scopes::full()).await?;
    for table in ["users", "locations", "nodes", "servers", "server_variables"] {
        db::query!("SELECT setval(pg_get_serial_sequence({table}, 'id'), 1000)")
            .scalar::<i64>()
            .await?;
    }
    app.travel_to(NOW.parse::<Timestamp>().unwrap());
    let _wings = client::fake().with("*", 204);
    let _mail = mail::fake();

    let text = fs::read_to_string(format!("tests/fixtures/application-api/{file}.json")).unwrap();
    let exchanges: Vec<Value> = serde_json::from_str(&text).unwrap();
    for exchange in exchanges {
        let request = exchange["request"].as_str().unwrap();
        let (method, uri) = request.split_once(' ').unwrap();
        let pending = match method {
            "POST" => app.post(uri),
            "PATCH" => app.patch(uri),
            other => panic!("no write method {other}"),
        };
        let response = pending.token(token(1)).json(body.clone()).await;

        let status = exchange["status"].as_u64().unwrap();
        assert_eq!(
            u64::from(response.status().as_u16()),
            status,
            "{request}: {}",
            response.text()
        );
        let mut want = expected(exchange["body"].clone());
        let mut got = response.json();
        // Rows the request creates have a fresh UUID, which a server also shows in its identifier and environment.
        if want["attributes"]["id"] == 1001
            && let (Some(old), Some(new)) = (want["attributes"]["uuid"].as_str(), got["attributes"]["uuid"].as_str())
        {
            let text = want.to_string().replace(old, new).replace(&old[..8], &new[..8]);
            want = serde_json::from_str(&text).unwrap();
        }
        relative_links(&mut want);
        relative_links(&mut got);
        let mut found = Vec::new();
        differences("", &want, &got, &mut found);
        assert!(found.is_empty(), "{request}:\n  {}", found.join("\n  "));
    }

    Ok(())
}

#[laravel::test]
async fn creating_a_location_matches(app: Application) -> laravel::Result<()> {
    replay_write(
        &app,
        "locations.store",
        json!({ "short": "ap-south", "long": "Asia Pacific \"South\"" }),
    )
    .await
}

#[laravel::test]
async fn updating_a_location_matches(app: Application) -> laravel::Result<()> {
    replay_write(
        &app,
        "locations.update",
        json!({ "short": "us-east-1", "long": "US East (renamed)" }),
    )
    .await
}

#[laravel::test]
async fn creating_a_node_matches(app: Application) -> laravel::Result<()> {
    replay_write(&app, "nodes.store", node_body()).await
}

#[laravel::test]
async fn updating_a_node_matches(app: Application) -> laravel::Result<()> {
    let body = merged(node_body(), json!({ "name": "node-alpha-renamed", "memory": 16384 }));
    replay_write(&app, "nodes.update", body).await
}

#[laravel::test]
async fn creating_a_user_matches(app: Application) -> laravel::Result<()> {
    let body = json!({
        "username": "created", "email": "created@example.test", "first_name": "Cre", "last_name": "Ated",
        "external_id": "ext-created"
    });
    replay_write(&app, "users.store", body).await
}

#[laravel::test]
async fn updating_a_user_matches(app: Application) -> laravel::Result<()> {
    replay_write(&app, "users.update", user_body()).await
}

#[laravel::test]
async fn updating_a_user_with_an_include_in_the_body_matches(app: Application) -> laravel::Result<()> {
    replay_write(
        &app,
        "users.update.body-include",
        merged(user_body(), json!({ "include": "servers" })),
    )
    .await
}

fn environment() -> Value {
    json!({ "SERVER_JARFILE": "server.jar", "BUILD_NUMBER": "42", "HIDDEN_TOKEN": "abc" })
}

#[laravel::test]
async fn creating_a_server_matches(app: Application) -> laravel::Result<()> {
    let body = json!({
        "name": "Created Server", "description": "Created through the API", "external_id": "ext-created", "user": 2,
        "egg": 1, "docker_image": "ghcr.io/pterodactyl/yolks:java_21", "startup": "java -jar {{SERVER_JARFILE}}",
        "environment": environment(),
        "limits": { "memory": 512, "swap": 0, "disk": 1024, "io": 500, "cpu": 100 },
        "feature_limits": { "databases": 1, "allocations": 2, "backups": 3 },
        "allocation": { "default": 4, "additional": [5] }, "start_on_completion": false
    });
    replay_write(&app, "servers.store", body).await
}

#[laravel::test]
async fn changing_a_servers_details_matches(app: Application) -> laravel::Result<()> {
    let body = json!({
        "name": "Survival Renamed", "user": 3, "external_id": "ext-survival-2", "description": "Renamed via API"
    });
    replay_write(&app, "servers/details.update", body).await
}

#[laravel::test]
async fn changing_a_servers_build_matches(app: Application) -> laravel::Result<()> {
    let body = json!({
        "allocation": 1, "add_allocations": [4], "remove_allocations": [2],
        "limits": { "memory": 4096, "swap": 0, "io": 500, "cpu": 300, "disk": 20480, "threads": "0-1" },
        "feature_limits": { "databases": 6, "backups": 7, "allocations": 8 }
    });
    replay_write(&app, "servers/build.update", body).await
}

#[laravel::test]
async fn changing_a_servers_startup_matches(app: Application) -> laravel::Result<()> {
    let body = json!({
        "startup": "java -jar {{SERVER_JARFILE}}", "environment": merged(environment(), json!({ "SERVER_JARFILE": "renamed.jar" })),
        "egg": 1, "image": "ghcr.io/pterodactyl/yolks:java_17", "skip_scripts": true
    });
    replay_write(&app, "servers/startup.update", body).await
}
