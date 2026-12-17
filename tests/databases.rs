//! These run against a real MySQL or MariaDB server, set by `TEST_DATABASE_HOST`, `TEST_DATABASE_PORT`,
//! `TEST_DATABASE_USERNAME` and `TEST_DATABASE_PASSWORD` (CI runs one). Each test cleans up what it makes there.

use app::databases::{self, Credentials};
use app::models::{Allocation, Database, DatabaseHost, Node, Server, Subuser, User};
use app::permissions::Permission;
use laravel::db::{AssertSqlSafe, Json};
use laravel::model::create;
use laravel::testing::prelude::*;

/// Each test gets a fresh panel database, so server ids, and with them database and user names, repeat across tests.
/// Tests that make databases on the shared MariaDB take turns.
static MARIADB: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct Mariadb {
    host: String,
    port: i32,
    username: String,
    password: String,
}

fn mariadb() -> Mariadb {
    let env = |name: &str, default: &str| std::env::var(name).unwrap_or_else(|_| default.to_owned());
    Mariadb {
        host: env("TEST_DATABASE_HOST", "127.0.0.1"),
        port: env("TEST_DATABASE_PORT", "3306").parse().unwrap(),
        username: env("TEST_DATABASE_USERNAME", "root"),
        password: env("TEST_DATABASE_PASSWORD", "pterodactyl"),
    }
}

fn without_random_hosts() -> Application {
    app::testing::configure()
        .with_env("PTERODACTYL_CLIENT_DATABASES_ALLOW_RANDOM", "false")
        .create()
}

struct Setup {
    owner: User,
    server: Server,
}

async fn server_with(database_limit: i32) -> laravel::Result<Setup> {
    let owner = User::factory().create().await?;
    let node = create!(Node::factory() {}).await?;
    let allocation = create!(Allocation::factory() { node: &node }).await?;
    let server = create!(Server::factory() {
        node: &node,
        allocation: &allocation,
        owner: &owner,
        database_limit,
    })
    .await?;

    Ok(Setup { owner, server })
}

/// The test MariaDB as a host, for the given node, or any node.
async fn host(node_id: Option<u64>) -> laravel::Result<DatabaseHost> {
    let m = mariadb();
    create!(DatabaseHost {
        name: "Test MariaDB",
        host: m.host,
        port: m.port,
        username: m.username,
        password: m.password,
        node_id,
    })
    .await
}

fn url(server: &Server, path: &str) -> String {
    format!("/api/v1/servers/{}/databases{path}", server.uuid)
}

/// Whether the user can sign in to the host and use its database.
async fn can_use(username: &str, password: &str, database: &str) -> bool {
    let m = mariadb();
    let Ok(connection) = databases::connect(Credentials {
        host: &m.host,
        port: m.port,
        username,
        password,
    }) else {
        return false;
    };
    let result = connection
        .query(AssertSqlSafe(format!(
            "CREATE TABLE IF NOT EXISTS `{database}`.`probe` (id INT)"
        )))
        .statement()
        .await;
    result.is_ok()
}

/// Whether the host has the database.
async fn exists(database: &str) -> laravel::Result<bool> {
    let m = mariadb();
    let connection = databases::connect(Credentials {
        host: &m.host,
        port: m.port,
        username: &m.username,
        password: &m.password,
    })?;
    let rows = connection
        .query(AssertSqlSafe(format!("SHOW DATABASES LIKE '{database}'")))
        .select()
        .await?;

    Ok(!rows.is_empty())
}

#[laravel::test]
async fn admins_add_hosts_the_panel_can_sign_in_to(app: Application) -> laravel::Result<()> {
    let _turn = MARIADB.lock().await;
    let admin = User::factory().admin().create().await?;
    let m = mariadb();
    let input = |password: &str| {
        json!({
            "name": "Main",
            "host": m.host,
            "port": m.port,
            "username": m.username,
            "password": password,
        })
    };

    let refused = app
        .post("/api/v1/admin/database-hosts")
        .acting_as(&admin)
        .json(input("wrong"))
        .await
        .assert_invalid(&["host"])
        .json();
    // The host's own reason, not the driver's.
    let message = refused["errors"]["host"][0].as_str().unwrap();
    assert!(message.contains("Access denied"), "{message}");
    let created = app
        .post("/api/v1/admin/database-hosts")
        .acting_as(&admin)
        .json(input(&m.password))
        .await
        .assert_status(201)
        .json();
    assert_eq!(created["databases_count"], 0);
    assert!(created.get("password").is_none());
    let id = created["id"].as_u64().unwrap();

    // A blank password keeps the saved one, which still signs in.
    let mut renamed = input("");
    renamed["name"] = json!("Primary");
    app.put(format!("/api/v1/admin/database-hosts/{id}"))
        .acting_as(&admin)
        .json(renamed)
        .await
        .assert_ok();
    assert_eq!(DatabaseHost::find_or_fail(id).await?.name, "Primary");

    app.delete(format!("/api/v1/admin/database-hosts/{id}"))
        .acting_as(&admin)
        .await
        .assert_no_content();

    let user = User::factory().create().await?;
    app.get("/api/v1/admin/database-hosts")
        .acting_as(&user)
        .await
        .assert_forbidden();

    Ok(())
}

#[laravel::test]
async fn databases_are_made_rotated_and_deleted_on_the_host(app: Application) -> laravel::Result<()> {
    let _turn = MARIADB.lock().await;
    let setup = server_with(2).await?;
    let host = host(Some(setup.server.node_id)).await?;

    let created = app
        .post(url(&setup.server, ""))
        .acting_as(&setup.owner)
        .json(json!({ "database": "world" }))
        .await
        .assert_status(201)
        .json();
    let name = format!("s{}_world", setup.server.id);
    assert_eq!(created["name"], name.as_str());
    assert_eq!(created["remote"], "%");
    assert_eq!(created["host"]["address"], host.host.as_str());
    let username = created["username"].as_str().unwrap().to_owned();
    let first = created["password"].as_str().unwrap().to_owned();
    assert!(can_use(&username, &first, &name).await);
    let id = created["id"].as_u64().unwrap();

    let rotated = app
        .post(url(&setup.server, &format!("/{id}/password")))
        .acting_as(&setup.owner)
        .await
        .assert_ok()
        .json();
    let second = rotated["password"].as_str().unwrap().to_owned();
    assert_ne!(first, second);
    assert!(can_use(&username, &second, &name).await);
    assert!(!can_use(&username, &first, &name).await);

    app.delete(url(&setup.server, &format!("/{id}")))
        .acting_as(&setup.owner)
        .await
        .assert_no_content();
    assert!(!exists(&name).await?);
    assert!(!can_use(&username, &second, &name).await);
    assert!(Database::find(id).await?.is_none());

    let events: Vec<String> = app::models::ActivityLog::query()
        .order_by(app::models::ActivityLog::id)
        .get()
        .await?
        .into_iter()
        .map(|log| log.event)
        .collect();
    assert_eq!(
        events,
        [
            "server:database.create",
            "server:database.rotate-password",
            "server:database.delete"
        ]
    );

    Ok(())
}

#[laravel::test]
async fn names_limits_and_hosts_are_checked(app: Application) -> laravel::Result<()> {
    let _turn = MARIADB.lock().await;
    let setup = server_with(1).await?;
    let post = |database: &str| {
        app.post(url(&setup.server, ""))
            .acting_as(&setup.owner)
            .json(json!({ "database": database }))
    };

    // No host for this node, or any.
    post("world").await.assert_status(503);

    let host = host(None).await?;
    post("bad name").await.assert_invalid(&["database"]);
    app.post(url(&setup.server, ""))
        .acting_as(&setup.owner)
        .json(json!({ "database": "world", "remote": "x'@'%" }))
        .await
        .assert_invalid(&["remote"]);

    // A host for any node does when the node has none.
    let created = post("world").await.assert_status(201).json();
    post("again").await.assert_status(409);

    let name = format!("s{}_world", setup.server.id);
    let database = Database::find_or_fail(created["id"].as_u64().unwrap()).await?;
    assert_eq!(database.database_host_id, host.id);
    databases::delete(database).await?;
    assert!(!exists(&name).await?);

    // None at all.
    let none = server_with(0).await?;
    app.post(url(&none.server, ""))
        .acting_as(&none.owner)
        .json(json!({ "database": "world" }))
        .await
        .assert_status(409);

    Ok(())
}

#[laravel::test(app = without_random_hosts)]
async fn hosts_for_other_nodes_can_be_kept_to_them(app: Application) -> laravel::Result<()> {
    let setup = server_with(1).await?;
    host(None).await?;

    app.post(url(&setup.server, ""))
        .acting_as(&setup.owner)
        .json(json!({ "database": "world" }))
        .await
        .assert_status(503);

    Ok(())
}

#[laravel::test]
async fn passwords_are_only_shown_to_those_who_may_see_them(app: Application) -> laravel::Result<()> {
    let setup = server_with(1).await?;
    let host = host(Some(setup.server.node_id)).await?;
    create!(Database {
        server_id: setup.server.id,
        database_host_id: host.id,
        database: format!("s{}_shown", setup.server.id),
        username: "u_shown",
        remote: "%",
        password: "hunter2",
    })
    .await?;
    let helper = User::factory().create().await?;
    create!(Subuser {
        user_id: helper.id,
        server_id: setup.server.id,
        permissions: Json(vec![Permission::WebsocketConnect, Permission::DatabaseRead]),
    })
    .await?;

    let listed = app
        .get(url(&setup.server, ""))
        .acting_as(&helper)
        .await
        .assert_ok()
        .json();
    assert_eq!(listed[0]["password"], serde_json::Value::Null);
    let listed = app
        .get(url(&setup.server, ""))
        .acting_as(&setup.owner)
        .await
        .assert_ok()
        .json();
    assert_eq!(listed[0]["password"], "hunter2");

    app.post(url(&setup.server, ""))
        .acting_as(&helper)
        .json(json!({ "database": "mine" }))
        .await
        .assert_forbidden();

    Ok(())
}

#[laravel::test]
async fn hosts_with_databases_and_deleted_servers(app: Application) -> laravel::Result<()> {
    let _turn = MARIADB.lock().await;
    let admin = User::factory().admin().create().await?;
    let setup = server_with(1).await?;
    let host = host(Some(setup.server.node_id)).await?;
    app.post(url(&setup.server, ""))
        .acting_as(&setup.owner)
        .json(json!({ "database": "world" }))
        .await
        .assert_status(201);

    app.delete(format!("/api/v1/admin/database-hosts/{}", host.id))
        .acting_as(&admin)
        .await
        .assert_status(409);

    // Deleting the server takes its databases off the host. Wings isn't there, so it's forced.
    let _wings = laravel::http::client::fake().with("*", 204);
    app.delete(format!("/api/v1/admin/servers/{}", setup.server.id))
        .acting_as(&admin)
        .await
        .assert_no_content();
    assert!(!exists(&format!("s{}_world", setup.server.id)).await?);
    assert_eq!(Database::query().count().await?, 0);

    Ok(())
}

/// A root admin's application key that may do everything, as the bearer token.
async fn application_key() -> laravel::Result<String> {
    let admin = User::factory().admin().create().await?;
    let token = app::models::ApiKey::generate(app::models::KeyKind::Application);
    create!(app::models::ApiKey {
        user_id: admin.id,
        kind: app::models::KeyKind::Application,
        identifier: token.identifier,
        token_hash: token.token_hash,
        description: "Billing",
        allowed_ips: Json(Vec::<String>::new()),
        scopes: Json(app::models::Scopes::full()),
    })
    .await?;

    Ok(token.token)
}

#[laravel::test]
async fn the_application_api_makes_rotates_and_deletes_databases(app: Application) -> laravel::Result<()> {
    let _turn = MARIADB.lock().await;
    let setup = server_with(1).await?;
    let host = host(None).await?;
    let token = application_key().await?;
    let base = format!("/api/application/servers/{}/databases", setup.server.id);

    let created = app
        .post(format!("{base}?include=password,host"))
        .token(&token)
        .json(json!({ "database": "apidb", "remote": "%", "host": host.id }))
        .await
        .assert_status(201)
        .json();
    let name = format!("s{}_apidb", setup.server.id);
    let id = created["attributes"]["id"].as_u64().unwrap();
    assert_eq!(created["object"], "server_database");
    assert_eq!(created["attributes"]["database"], name.as_str());
    assert_eq!(
        created["attributes"]["relationships"]["host"]["attributes"]["id"],
        host.id
    );
    assert!(
        created["meta"]["resource"]
            .as_str()
            .unwrap()
            .ends_with(&format!("{base}/{id}"))
    );
    let username = created["attributes"]["username"].as_str().unwrap().to_owned();
    let first = created["attributes"]["relationships"]["password"]["attributes"]["password"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(can_use(&username, &first, &name).await);

    app.post(&base)
        .token(&token)
        .json(json!({ "database": "second", "remote": "%", "host": host.id }))
        .await
        .assert_status(400)
        .assert_json_path("errors.0.code", json!("TooManyDatabasesException"));

    app.post(format!("{base}/{id}/reset-password"))
        .token(&token)
        .await
        .assert_no_content();
    let second = app
        .get(format!("{base}/{id}?include=password"))
        .token(&token)
        .await
        .json()["attributes"]["relationships"]["password"]["attributes"]["password"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_ne!(first, second);
    assert!(can_use(&username, &second, &name).await);

    app.delete(format!("{base}/{id}"))
        .token(&token)
        .await
        .assert_no_content();
    assert!(!exists(&name).await?);
    assert!(Database::find(id).await?.is_none());

    Ok(())
}
