//! `p:import` against a real MariaDB holding a Pterodactyl Panel 1.11 schema (`tests/fixtures`), set by the same
//! `TEST_DATABASE_*` variables as `tests/databases.rs`. Each test makes its own database there and drops it.

use app::import::{self, Source, Version};
use app::models::{
    Access, ActivityLog, ActivityLogSubject, Allocation, ApiKey, Backup, Database, DatabaseHost, Egg, EggVariable,
    KeyKind, Node, Schedule, Server, ServerVariable, SshKey, Subuser, Tag, Task, User,
};
use app::permissions::Permission;
use laravel::config::database::ConnectionConfig;
use laravel::crypt::{Cipher, Encrypter};
use laravel::db::{self, AssertSqlSafe, Connection};
use laravel::testing::prelude::*;

const SCHEMA: &str = include_str!("fixtures/pterodactyl-1.11.sql");
/// The old panel's APP_KEY.
const OLD_KEY: &str = "base64:2nLsGFGzyoae2ax3EF2Lyq/hH6QghBGLIq5uL+Gp8/w=";
/// `password`, hashed by the PHP panel.
const OLD_PASSWORD_HASH: &str = "$2y$10$92IXUNpkjO0rOQ5byMi.Ye4oKoEa3Ro9llC/.og/at2.uheWG/igi";

struct OldPanel {
    name: String,
    server: Connection,
    connection: Connection,
}

fn mysql_url(database: &str) -> String {
    let env = |name: &str, default: &str| std::env::var(name).unwrap_or_else(|_| default.to_owned());
    format!(
        "mysql://{}:{}@{}:{}/{database}",
        env("TEST_DATABASE_USERNAME", "root"),
        env("TEST_DATABASE_PASSWORD", "pterodactyl"),
        env("TEST_DATABASE_HOST", "127.0.0.1"),
        env("TEST_DATABASE_PORT", "3306"),
    )
}

impl OldPanel {
    /// A new database with the 1.11 schema, and its migrations as 1.11 left them.
    async fn v1() -> laravel::Result<Self> {
        let name = format!("ptero_import_{}", laravel::str::random(8).to_lowercase());
        let server = db::manager().connect(ConnectionConfig::new(mysql_url("")).max_connections(1))?;
        server
            .query(AssertSqlSafe(format!("CREATE DATABASE `{name}`")))
            .statement()
            .await?;
        let connection = db::manager().connect(ConnectionConfig::new(mysql_url(&name)).max_connections(1))?;
        let panel = Self {
            name,
            server,
            connection,
        };
        for statement in SCHEMA.split(";\n").map(str::trim).filter(|s| !s.is_empty()) {
            panel.sql(statement).await?;
        }
        panel
            .sql("DELETE FROM migrations WHERE migration = '2026_05_31_000000_add_sort_order_to_egg_variables_table'")
            .await?;
        panel.sql("ALTER TABLE egg_variables DROP COLUMN sort_order").await?;

        Ok(panel)
    }

    async fn sql(&self, statement: &str) -> laravel::Result<()> {
        self.connection
            .query(AssertSqlSafe(statement.to_owned()))
            .statement()
            .await?;

        Ok(())
    }

    async fn source(&self) -> laravel::Result<Source> {
        let connection = db::manager().connect(ConnectionConfig::new(mysql_url(&self.name)).max_connections(2))?;
        Source::open(connection, OLD_KEY).await
    }

    async fn drop(self) -> laravel::Result<()> {
        self.server
            .query(AssertSqlSafe(format!("DROP DATABASE `{}`", self.name)))
            .statement()
            .await?;

        Ok(())
    }
}

/// A secret as the PHP panel's `Crypt::encrypt` stores it.
fn encrypted(value: &str) -> String {
    Encrypter::new(OLD_KEY, Cipher::Aes256Cbc)
        .unwrap()
        .encrypt_string(&format!("s:{}:\"{value}\";", value.len()))
        .unwrap()
}

#[laravel::test]
async fn users_keep_their_passwords_two_factor_and_keys(app: Application) -> laravel::Result<()> {
    let old = OldPanel::v1().await?;
    let secret = encrypted("JBSWY3DPEHPK3PXP");
    let token = encrypted("abcdefghijklmnopqrstuvwxyz012345");
    let application_token = encrypted("zyxwvutsrqponmlkjihgfedcba543210");
    old.sql(&format!(
        "INSERT INTO users (id, external_id, uuid, username, email, name_first, name_last, password, language, root_admin, \
         use_totp, totp_secret, totp_authenticated_at, gravatar, created_at, updated_at) VALUES \
         (3, 'billing-3', '5f2e1c3a-1b2c-4d5e-8f90-112233445566', 'Admin', 'Admin@Example.com', 'Ada', 'Lovelace', \
          '{OLD_PASSWORD_HASH}', 'en', 1, 1, '{secret}', '2024-03-01 10:00:00', 1, '2024-01-01 00:00:00', NULL), \
         (7, 'billing-3', '6a3f2d4b-2c3d-4e6f-9a01-223344556677', 'player', 'player@example.com', NULL, NULL, \
          '{OLD_PASSWORD_HASH}', 'en', 0, 0, NULL, NULL, 1, NULL, NULL)"
    ))
    .await?;
    old.sql(
        "INSERT INTO user_ssh_keys (id, user_id, name, fingerprint, public_key, created_at, deleted_at) VALUES \
         (1, 7, 'laptop', 'SHA256:abc', 'ssh-ed25519 AAAA', '2024-01-01 00:00:00', NULL), \
         (2, 7, 'old', 'SHA256:def', 'ssh-ed25519 BBBB', '2024-01-01 00:00:00', '2024-02-01 00:00:00')",
    )
    .await?;
    old.sql(&format!(
        "INSERT INTO api_keys (id, user_id, key_type, identifier, token, allowed_ips, memo, created_at, \
         r_servers, r_nodes, r_allocations, r_users, r_locations, r_nests, r_eggs, r_database_hosts, \
         r_server_databases) VALUES \
         (4, 7, 1, 'ptlc_AbCdEfGhIjK', '{token}', '[\"10.0.0.0/8\",\"127.0.0.1\"]', 'CI', '2024-01-01 00:00:00', \
          0, 0, 0, 0, 0, 0, 0, 0, 0), \
         (5, 3, 2, 'ptla_AbCdEfGhIjK', '{application_token}', '[]', 'billing', NULL, 3, 1, 0, 3, 0, 1, 2, 0, 0)"
    ))
    .await?;

    let source = old.source().await?;
    assert_eq!(source.version(), Version::V1);
    let report = import::run(&source).await?;
    old.drop().await?;

    let admin = User::find_or_fail(3).await?;
    assert_eq!(admin.username, "admin");
    assert_eq!(admin.email, "admin@example.com");
    assert_eq!(admin.name, "Ada Lovelace");
    assert!(admin.root_admin);
    assert_eq!(
        admin.totp_secret.as_deref().map(String::as_str),
        Some("JBSWY3DPEHPK3PXP")
    );
    assert!(admin.totp_enabled_at.is_some());
    let player = User::find_or_fail(7).await?;
    assert_eq!(player.name, "player");
    assert!(player.totp_secret.is_none());

    // The old password still signs in.
    app.post("/api/v1/auth/login")
        .json(json!({ "user": "player", "password": "password" }))
        .await
        .assert_ok();

    let keys = SshKey::all().await?;
    assert_eq!(keys.len(), 1);
    assert_eq!(keys[0].name, "laptop");

    let key = ApiKey::find_or_fail(4).await?;
    assert_eq!(key.allowed_ips.0, vec!["10.0.0.0/8".to_owned(), "127.0.0.1".to_owned()]);
    app.get("/api/v1/account")
        .token("ptlc_AbCdEfGhIjKabcdefghijklmnopqrstuvwxyz012345")
        .await
        .assert_ok();

    // Application keys keep working, with what their r_* columns allowed.
    let application = ApiKey::find_or_fail(5).await?;
    assert_eq!(application.kind, KeyKind::Application);
    assert_eq!(application.scopes.servers, Access::Write);
    assert_eq!(application.scopes.nodes, Access::Read);
    assert_eq!(application.scopes.eggs, Access::Write);
    assert_eq!(application.scopes.locations, Access::None);
    let application_token = "ptla_AbCdEfGhIjKzyxwvutsrqponmlkjihgfedcba543210";
    app.get("/api/application/users/external/billing-3")
        .token(application_token)
        .await
        .assert_ok()
        .assert_json_path("attributes.id", json!(3));
    app.get("/api/application/locations")
        .token(application_token)
        .await
        .assert_forbidden();
    // 1.x let two users share an external ID; the first keeps it.
    assert!(player.external_id.is_none());

    // New rows don't collide with the copied ids.
    let next = User::factory().create().await?;
    assert!(next.id > 7);

    assert!(report.notes.iter().any(|note| note.contains("recovery codes")));
    assert!(report.notes.iter().any(|note| note.contains("shared an external ID")));

    Ok(())
}

#[laravel::test]
async fn only_an_empty_panel_is_filled(_app: Application) -> laravel::Result<()> {
    let old = OldPanel::v1().await?;
    User::factory().create().await?;

    let error = import::run(&old.source().await?).await.err().unwrap();
    old.drop().await?;
    assert!(error.to_string().contains("already has data"), "{error}");

    Ok(())
}

#[laravel::test]
async fn the_key_and_release_are_checked(_app: Application) -> laravel::Result<()> {
    let old = OldPanel::v1().await?;
    let connection = db::manager().connect(ConnectionConfig::new(mysql_url(&old.name)))?;
    let error = Source::open(connection, "base64:short").await.err().unwrap();
    assert!(error.to_string().contains("APP_KEY"), "{error}");

    old.sql("DELETE FROM migrations WHERE migration = '2024_07_13_091852_clear_unused_allocation_notes'")
        .await?;
    let error = old.source().await.err().unwrap();
    old.drop().await?;
    assert!(error.to_string().contains("1.11"), "{error}");

    Ok(())
}

const NODE_TOKEN: &str = "nodetokennodetokennodetokennodetokennodetokennodetokennodetoken12";

/// One of everything a panel has, owned by user 1, on node 1.
async fn seed(old: &OldPanel) -> laravel::Result<()> {
    let node_token = encrypted(NODE_TOKEN);
    let host_password = encrypted("hostpass");
    let database_password = encrypted("dbpass");
    // The old schema's rows point at each other; they're added in whatever order reads best.
    old.sql("SET FOREIGN_KEY_CHECKS = 0").await?;
    for statement in [
        format!(
            "INSERT INTO users (id, uuid, username, email, password, language, root_admin, use_totp, gravatar) VALUES \
             (1, '11111111-1111-4111-8111-111111111111', 'owner', 'owner@example.com', '{OLD_PASSWORD_HASH}', 'en', \
              0, 0, 1), \
             (2, '22222222-2222-4222-8222-222222222222', 'friend', 'friend@example.com', '{OLD_PASSWORD_HASH}', 'en', \
              0, 0, 1)"
        ),
        "INSERT INTO locations (id, short, `long`) VALUES (4, 'eu', 'Europe')".to_owned(),
        format!(
            "INSERT INTO settings (`key`, value) VALUES ('settings::app:name', 'Old Panel'), \
             ('settings::mail:mailers:smtp:host', 'smtp.old.example'), ('settings::mail:mailers:smtp:port', '587'), \
             ('settings::mail:mailers:smtp:encryption', 'tls'), ('settings::mail:mailers:smtp:password', '{}'), \
             ('settings::mail:from:address', 'panel@old.example'), ('settings::pterodactyl:auth:2fa_required', '1')",
            encrypted("smtp-pass")
        ),
        format!(
            "INSERT INTO nodes (id, uuid, public, name, location_id, fqdn, scheme, behind_proxy, maintenance_mode, \
             memory, memory_overallocate, disk, disk_overallocate, upload_size, daemon_token_id, daemon_token, \
             daemonListen, daemonSFTP, daemonBase) VALUES \
             (5, '55555555-5555-4555-8555-555555555555', 1, 'Node One', 4, 'node.example.com', 'https', 0, 0, \
              8192, 0, 100000, 0, 100, 'TokenIdTokenId16', '{node_token}', 8080, 2022, '/var/lib/pterodactyl/volumes')"
        ),
        "INSERT INTO allocations (id, node_id, ip, ip_alias, port, server_id) VALUES \
         (10, 5, '203.0.113.5', 'play.example.com', 25565, 20), (11, 5, '203.0.113.5', NULL, 25566, 20), \
         (12, 5, '203.0.113.5', NULL, 25567, NULL)"
            .to_owned(),
        "INSERT INTO nests (id, uuid, author, name) VALUES \
         (1, 'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa', 'a@example.com', 'Minecraft'), \
         (2, 'bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb', 'a@example.com', 'Minecraft!')"
            .to_owned(),
        r#"INSERT INTO eggs (id, uuid, nest_id, author, name, features, docker_images, file_denylist, config_files,
           config_startup, config_logs, config_stop, config_from, startup, script_container, copy_script_from,
           script_entry, script_is_privileged, script_install, force_outgoing_ip) VALUES
           (6, 'cccccccc-cccc-4ccc-8ccc-cccccccccccc', 1, 'a@example.com', 'Vanilla', '["eula"]',
            '{"Java 21":"ghcr.io/pterodactyl/yolks:java_21","Java 17":"ghcr.io/pterodactyl/yolks:java_17"}', '[]',
            '{"server.properties":{"parser":"properties"}}', '{"done":")! For help"}', '{}', 'stop', NULL,
            'java -jar server.jar', 'alpine', NULL, 'ash', 1, 'echo install', 0),
           (7, 'dddddddd-dddd-4ddd-8ddd-dddddddddddd', 2, 'a@example.com', 'Paper', NULL,
            '["ghcr.io/pterodactyl/yolks:java_17"]', NULL, NULL, NULL, NULL, NULL, 6,
            'java -jar paper.jar', 'debian', 6, 'bash', 0, NULL, 1)"#
            .to_owned(),
        "INSERT INTO egg_variables (id, egg_id, name, description, env_variable, default_value, user_viewable, \
         user_editable, rules) VALUES \
         (30, 7, 'Version', 'Which version', 'VERSION', 'latest', 1, 1, 'required|string'), \
         (31, 7, 'Build', 'Which build', 'BUILD', '', 1, 0, NULL)"
            .to_owned(),
        "INSERT INTO mounts (id, uuid, name, source, target, read_only, user_mountable) VALUES \
         (8, 'eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee', 'maps', '/srv/maps', '/maps', 1, 1)"
            .to_owned(),
        "INSERT INTO egg_mount (egg_id, mount_id) VALUES (7, 8)".to_owned(),
        "INSERT INTO mount_node (node_id, mount_id) VALUES (5, 8)".to_owned(),
        "INSERT INTO servers (id, uuid, uuidShort, node_id, name, description, status, skip_scripts, owner_id, \
         memory, swap, disk, io, cpu, threads, oom_disabled, allocation_id, nest_id, egg_id, startup, image, \
         allocation_limit, database_limit, backup_limit, installed_at) VALUES \
         (20, 'ffffffff-ffff-4fff-8fff-ffffffffffff', 'ffffffff', 5, 'Survival', 'Main world', 'suspended', 0, 1, \
          2048, 0, 10000, 500, 200, '', 1, 10, 2, 7, 'java -jar paper.jar', 'ghcr.io/pterodactyl/yolks:java_17', \
          3, NULL, 2, '2024-01-01 00:00:00')"
            .to_owned(),
        "INSERT INTO server_variables (id, server_id, variable_id, variable_value) VALUES (40, 20, 30, '1.20.4')"
            .to_owned(),
        "INSERT INTO mount_server (server_id, mount_id) VALUES (20, 8)".to_owned(),
        r#"INSERT INTO subusers (id, user_id, server_id, permissions) VALUES
           (50, 2, 20, '["websocket.connect","control.console","control.*","file.read"]')"#
            .to_owned(),
        r#"INSERT INTO backups (id, server_id, uuid, is_successful, is_locked, name, ignored_files, disk, bytes,
           completed_at, deleted_at) VALUES
           (60, 20, '12121212-1212-4121-8121-121212121212', 1, 1, 'Before update', '["*.log"]', 's3', 1024,
            '2024-01-02 00:00:00', NULL),
           (61, 20, '13131313-1313-4131-8131-131313131313', 1, 0, 'Deleted', '[]', 'wings', 1, NULL,
            '2024-01-03 00:00:00')"#
            .to_owned(),
        "INSERT INTO schedules (id, server_id, name, cron_day_of_week, cron_month, cron_day_of_month, cron_hour, \
         cron_minute, is_active, is_processing, only_when_online) VALUES \
         (70, 20, 'Nightly', '*', '*', '*', '3', '0', 1, 1, 0)"
            .to_owned(),
        "INSERT INTO tasks (id, schedule_id, sequence_id, action, payload, time_offset, is_queued, \
         continue_on_failure) VALUES \
         (80, 70, 1, 'command', 'say Restarting', 0, 1, 0), (81, 70, 2, 'power', 'restart', 30, 0, 1)"
            .to_owned(),
        format!(
            "INSERT INTO database_hosts (id, name, host, port, username, password, node_id) VALUES \
             (90, 'Main MySQL', '10.0.0.2', 3306, 'pterodactyl', '{host_password}', 5)"
        ),
        format!(
            "INSERT INTO `databases` (id, server_id, database_host_id, `database`, username, remote, password, \
             max_connections) VALUES (95, 20, 90, 's20_world', 'u20_abc', '%', '{database_password}', 0)"
        ),
        r#"INSERT INTO activity_logs (id, batch, event, ip, description, actor_type, actor_id, properties, timestamp)
           VALUES (100, NULL, 'server:power.start', '198.51.100.7', NULL, 'user', 1, '{"action":"start"}',
            '2024-01-05 12:00:00'),
           (101, NULL, 'server:console.command', 'not an ip', NULL, NULL, NULL, '[]', '2024-01-05 12:01:00')"#
            .to_owned(),
        "INSERT INTO activity_log_subjects (id, activity_log_id, subject_type, subject_id) VALUES \
         (110, 100, 'server', 20), (111, 101, 'server_database', 95)"
            .to_owned(),
        "INSERT INTO server_transfers (id, server_id, successful, old_node, new_node, old_allocation, \
         new_allocation, archived) VALUES (120, 20, NULL, 5, 5, 10, 12, 0)"
            .to_owned(),
    ] {
        old.sql(&statement).await?;
    }

    Ok(())
}

#[laravel::test]
async fn a_whole_panel_comes_across_and_wings_keeps_working(app: Application) -> laravel::Result<()> {
    let old = OldPanel::v1().await?;
    seed(&old).await?;
    let report = import::run(&old.source().await?).await?;
    old.drop().await?;

    let node = Node::find_or_fail(5).await?;
    assert_eq!(node.daemon_token.as_str(), NODE_TOKEN);
    assert_eq!(node.daemon_listen, 8080);

    // Wings, still configured for the old panel, signs in with its old token and gets its server.
    let token = format!("TokenIdTokenId16.{NODE_TOKEN}");
    let configuration = app
        .get("/api/remote/servers/ffffffff-ffff-4fff-8fff-ffffffffffff")
        .token(&token)
        .await
        .assert_ok()
        .json();
    assert_eq!(configuration["settings"]["suspended"], true);
    assert_eq!(configuration["settings"]["environment"]["VERSION"], "1.20.4");
    assert_eq!(configuration["settings"]["allocations"]["default"]["port"], 25565);
    assert_eq!(configuration["process_configuration"]["stop"]["value"], "stop");

    let server = Server::find_or_fail(20).await?;
    assert_eq!(server.short_id, "ffffffff");
    assert_eq!(server.database_limit, 0);
    assert_eq!(server.allocation_limit, 3);
    assert!(server.threads.is_none());
    assert_eq!(Allocation::find_or_fail(11).await?.server_id, Some(20));
    assert_eq!(Allocation::find_or_fail(12).await?.server_id, None);
    assert_eq!(ServerVariable::all().await?.len(), 1);

    // Paper takes Vanilla's configuration and install script, as the old panel resolved them.
    let vanilla = Egg::find_or_fail(6).await?;
    assert_eq!(vanilla.docker_images.0[0].name, "Java 21");
    let paper = Egg::find_or_fail(7).await?;
    assert_eq!(paper.config_startup, json!({ "done": ")! For help" }));
    assert_eq!(paper.config_stop.as_deref(), Some("stop"));
    assert_eq!(paper.script_install.as_deref(), Some("echo install"));
    assert_eq!(paper.script_container, "alpine");
    assert!(paper.script_is_privileged);
    assert_eq!(paper.startup, "java -jar paper.jar");
    assert_eq!(paper.docker_images.0[0].image, "ghcr.io/pterodactyl/yolks:java_17");
    assert_eq!(EggVariable::find_or_fail(31).await?.rules, "");

    // Nests became tags; two that slugify the same get different slugs.
    let mut tags: Vec<_> = Tag::all()
        .await?
        .into_iter()
        .map(|tag| (tag.slug, tag.legacy_nest_id))
        .collect();
    tags.sort();
    assert_eq!(
        tags,
        [("minecraft".to_owned(), Some(1)), ("minecraft-2".to_owned(), Some(2))]
    );

    let subuser = Subuser::find_or_fail(50).await?;
    assert_eq!(
        subuser.permissions.0,
        [
            Permission::WebsocketConnect,
            Permission::ControlConsole,
            Permission::FileRead
        ]
    );

    let backups = Backup::all().await?;
    assert_eq!(backups.len(), 1);
    assert_eq!(backups[0].ignored_files.0, ["*.log"]);

    assert!(!Schedule::find_or_fail(70).await?.is_processing);
    assert!(!Task::find_or_fail(80).await?.is_queued);

    assert_eq!(DatabaseHost::find_or_fail(90).await?.password.as_str(), "hostpass");
    let database = Database::find_or_fail(95).await?;
    assert_eq!(database.password.as_str(), "dbpass");
    assert_eq!(database.max_connections, None);

    assert_eq!(ActivityLog::find_or_fail(100).await?.actor_id, Some(1));
    assert_eq!(ActivityLog::find_or_fail(101).await?.ip.to_string(), "0.0.0.0");
    assert_eq!(ActivityLogSubject::find_or_fail(111).await?.subject_type, "database");

    // The owner sees the server, and their activity.
    let owner = User::find_or_fail(1).await?;
    app.get("/api/v1/servers/ffffffff/activity")
        .acting_as(&owner)
        .await
        .assert_ok();

    assert!(report.notes.iter().any(|note| note.contains("being moved")));
    assert!(report.notes.iter().any(|note| note.contains("1 other panel settings")));
    let settings = app::settings::Settings::load().await?;
    assert_eq!(settings.name(), "Old Panel");
    let smtp = settings.smtp()?;
    assert_eq!(smtp.host.as_deref(), Some("smtp.old.example"));
    assert_eq!(smtp.port, Some(587));
    assert_eq!(smtp.encryption.as_deref(), Some("starttls"));
    assert_eq!(smtp.password.as_deref(), Some("smtp-pass"));
    assert_eq!(settings.from().email(), "panel@old.example");
    assert!(report.counts.contains(&("servers", 1)));

    Ok(())
}

#[laravel::test]
async fn tags_come_from_2_x(_app: Application) -> laravel::Result<()> {
    let old = OldPanel::v1().await?;
    seed(&old).await?;
    for statement in [
        "CREATE TABLE tags (id int unsigned NOT NULL AUTO_INCREMENT PRIMARY KEY, name varchar(191) NOT NULL, \
         slug varchar(191) NOT NULL, color varchar(32) NULL, legacy_nest_id int unsigned NULL, \
         created_at timestamp NULL, updated_at timestamp NULL)",
        "CREATE TABLE taggables (tag_id int unsigned NOT NULL, kind varchar(20) NOT NULL DEFAULT 'egg', \
         taggable_type varchar(50) NOT NULL, taggable_id int unsigned NOT NULL)",
        "INSERT INTO tags (id, name, slug, color, legacy_nest_id) VALUES (3, 'Minecraft', 'minecraft', '#22c55e', 1), \
         (4, 'EU only', 'eu-only', NULL, NULL)",
        "INSERT INTO taggables (tag_id, taggable_type, taggable_id) VALUES (3, 'egg', 6), (3, 'egg', 7), \
         (4, 'node', 5)",
        "INSERT INTO migrations (migration, batch) VALUES ('2026_08_20_000001_create_tags_tables', 3)",
    ] {
        old.sql(statement).await?;
    }
    let source = old.source().await?;
    assert_eq!(source.version(), Version::V2);
    let report = import::run(&source).await?;
    old.drop().await?;

    let tag = Tag::find_or_fail(3).await?;
    assert_eq!(tag.color.as_deref(), Some("#22c55e"));
    assert_eq!(tag.legacy_nest_id, Some(1));
    let tagged = db::query!("SELECT COUNT(*) FROM egg_tag WHERE tag_id = 3")
        .scalar::<i64>()
        .await?;
    assert_eq!(tagged, Some(2));
    assert!(report.notes.iter().any(|note| note.contains("tags on nodes")));

    Ok(())
}

#[laravel::test]
async fn a_failed_import_copies_nothing(_app: Application) -> laravel::Result<()> {
    let old = OldPanel::v1().await?;
    seed(&old).await?;
    // Encrypted under some other key, so it fails after the users are in.
    let other = Encrypter::new(Encrypter::generate_key(Cipher::Aes256Cbc), Cipher::Aes256Cbc)
        .unwrap()
        .encrypt_string("s:3:\"abc\";")
        .unwrap();
    old.sql(&format!("UPDATE nodes SET daemon_token = '{other}'")).await?;

    let error = import::run(&old.source().await?).await.err().unwrap();
    old.drop().await?;
    assert!(error.to_string().contains("token of node Node One"), "{error}");
    assert!(User::all().await?.is_empty());

    Ok(())
}

#[laravel::test]
async fn the_command_copies_and_reports(app: Application) -> laravel::Result<()> {
    let old = OldPanel::v1().await?;
    seed(&old).await?;
    let command = format!("p:import --from {} --key {OLD_KEY} --force", mysql_url(&old.name));

    app.command(&command)
        .await
        .assert_successful()
        .assert_error_output_contains("Found a Pterodactyl Panel 1.11 database.")
        .assert_output_contains("servers")
        .assert_error_output_contains("being moved");
    // Run again, it refuses: the panel has data now.
    app.command(&command)
        .await
        .assert_failed()
        .assert_error_output_contains("Nothing was copied");
    old.drop().await?;

    Ok(())
}
