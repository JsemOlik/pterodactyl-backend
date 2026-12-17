use app::models::{ActivityLog, Allocation, Backup, Node, Server, ServerStatus, Subuser, User};
use app::permissions::Permission;
use jsonwebtoken::{DecodingKey, Validation, decode};
use laravel::db::Json;
use laravel::http::Method;
use laravel::http::client;
use laravel::model::create;
use laravel::testing::prelude::*;
use laravel::time::Timestamp;

struct Setup {
    owner: User,
    node: Node,
    server: Server,
}

async fn setup() -> laravel::Result<Setup> {
    let owner = User::factory().create().await?;
    let node = create!(Node::factory() { name: "Frankfurt", fqdn: "node.example.com", daemon_listen: 8080 }).await?;
    let allocation = create!(Allocation::factory() { node: &node }).await?;
    let server = create!(Server::factory() {
        node: &node,
        allocation: &allocation,
        owner: &owner,
        backup_limit: 3,
    })
    .await?;

    Ok(Setup { owner, node, server })
}

fn url(server: &Server, path: &str) -> String {
    format!("/api/v1/servers/{}/backups{path}", server.uuid)
}

fn wings_token(node: &Node) -> String {
    format!("{}.{}", node.daemon_token_id, node.daemon_token.as_str())
}

async fn events() -> laravel::Result<Vec<String>> {
    Ok(ActivityLog::query()
        .order_by(ActivityLog::id)
        .get()
        .await?
        .into_iter()
        .map(|log| log.event)
        .collect())
}

async fn reload(backup: &Backup) -> laravel::Result<Backup> {
    Backup::find_or_fail(backup.id).await
}

#[laravel::test]
async fn backups_start_on_wings_and_finish_when_it_reports(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let http = client::fake().with("*/backup", 204);

    let created = app
        .post(url(&setup.server, ""))
        .acting_as(&setup.owner)
        .json(json!({ "name": "  Before the update ", "ignored_files": ["logs/", " *.tmp "] }))
        .await
        .assert_status(201)
        .json();
    assert_eq!(created["name"], "Before the update");
    assert_eq!(created["state"], "pending");
    assert_eq!(created["ignored_files"], json!(["logs/", "*.tmp"]));
    let uuid = created["uuid"].as_str().unwrap().to_owned();
    http.assert_sent(|request| {
        request.method() == Method::POST
            && request.url() == format!("https://node.example.com:8080/api/servers/{}/backup", setup.server.uuid)
            && request.json::<serde_json::Value>().ok()
                == Some(json!({ "adapter": "wings", "uuid": uuid, "ignore": "logs/\n*.tmp" }))
    });

    // Wings reports back when the archive is written.
    app.post(format!("/api/remote/backups/{uuid}"))
        .token(wings_token(&setup.node))
        .json(json!({ "successful": true, "checksum": "abc123", "checksum_type": "sha1", "size": 4096, "parts": null }))
        .await
        .assert_no_content();
    let backup = app
        .get(url(&setup.server, &format!("/{uuid}")))
        .acting_as(&setup.owner)
        .await
        .assert_ok()
        .json();
    assert_eq!(backup["state"], "complete");
    assert_eq!(backup["checksum"], "sha1:abc123");
    assert_eq!(backup["bytes"], 4096);

    // Only once.
    app.post(format!("/api/remote/backups/{uuid}"))
        .token(wings_token(&setup.node))
        .json(json!({ "successful": false }))
        .await
        .assert_status(409);

    // Another node can't touch it.
    let other = Node::factory().create().await?;
    app.post(format!("/api/remote/backups/{uuid}"))
        .token(wings_token(&other))
        .json(json!({ "successful": true }))
        .await
        .assert_not_found();

    assert_eq!(events().await?, ["server:backup.start", "server:backup.complete"]);

    Ok(())
}

#[laravel::test]
async fn a_failed_backup_is_unlocked_and_frees_its_slot(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let _http = client::fake().with("*/backup", 204);

    let created = app
        .post(url(&setup.server, ""))
        .acting_as(&setup.owner)
        .json(json!({ "is_locked": true }))
        .await
        .assert_status(201)
        .json();
    assert!(created["name"].as_str().unwrap().starts_with("Backup at "));
    assert_eq!(created["is_locked"], true);

    app.post(format!("/api/remote/backups/{}", created["uuid"].as_str().unwrap()))
        .token(wings_token(&setup.node))
        .json(json!({ "successful": false }))
        .await
        .assert_no_content();
    let backup = Backup::first_where(Backup::server_id.eq(setup.server.id))
        .await?
        .unwrap();
    assert!(backup.is_failed());
    assert!(!backup.is_locked);
    assert_eq!(events().await?.last().unwrap(), "server:backup.fail");

    Ok(())
}

#[laravel::test]
async fn the_limit_counts_pending_and_finished_backups(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let _http = client::fake().with("*/backup", 204);
    create!(Backup::factory() { server: &setup.server }).await?;
    create!(Backup::factory() { server: &setup.server, completed_at: None::<Timestamp>, is_successful: false }).await?;
    create!(Backup::factory() { server: &setup.server, is_successful: false }).await?;

    // One finished, one pending, and the failed one doesn't count: one slot left.
    app.post(url(&setup.server, ""))
        .acting_as(&setup.owner)
        .json(json!({}))
        .await
        .assert_status(201);
    let full = app
        .post(url(&setup.server, ""))
        .acting_as(&setup.owner)
        .json(json!({}))
        .await;
    full.assert_status(409);
    assert!(full.text().contains("3 backups at most"));

    let none = create!(Server::factory() { node: &setup.node, owner: &setup.owner, backup_limit: 0 }).await?;
    app.post(url(&none, ""))
        .acting_as(&setup.owner)
        .json(json!({}))
        .await
        .assert_status(409);

    Ok(())
}

#[laravel::test]
async fn backups_are_throttled_per_server(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let _http = client::fake().with("*/backup", 204);
    let mut server = setup.server;
    laravel::model::update!(server { backup_limit: 10 }).await?;

    for _ in 0..2 {
        app.post(url(&server, ""))
            .acting_as(&setup.owner)
            .json(json!({}))
            .await
            .assert_status(201);
    }
    // Two per ten minutes by default, and deleting doesn't give them back.
    Backup::query().filter(Backup::server_id.eq(server.id)).delete().await?;
    app.post(url(&server, ""))
        .acting_as(&setup.owner)
        .json(json!({}))
        .await
        .assert_status(429);

    Ok(())
}

#[laravel::test]
async fn wings_refusing_marks_the_backup_failed(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let _http = client::fake().with("*/backup", client::failed_connection());

    app.post(url(&setup.server, ""))
        .acting_as(&setup.owner)
        .json(json!({ "is_locked": true }))
        .await
        .assert_status(502);
    let backup = Backup::first_where(Backup::server_id.eq(setup.server.id))
        .await?
        .unwrap();
    assert!(backup.is_failed());
    assert!(!backup.is_locked);
    assert!(events().await?.is_empty());

    Ok(())
}

#[laravel::test]
async fn locked_backups_are_kept_until_unlocked(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let http = client::fake().with("*/backup/*", 204);
    let backup = create!(Backup::factory() { server: &setup.server }).await?;
    let one = url(&setup.server, &format!("/{}", backup.uuid));

    app.put(format!("{one}/lock"))
        .acting_as(&setup.owner)
        .await
        .assert_ok()
        .assert_json_path("is_locked", true);
    app.delete(&one).acting_as(&setup.owner).await.assert_status(409);
    http.assert_nothing_sent();

    app.delete(format!("{one}/lock"))
        .acting_as(&setup.owner)
        .await
        .assert_ok()
        .assert_json_path("is_locked", false);
    app.delete(&one).acting_as(&setup.owner).await.assert_no_content();
    http.assert_sent(|request| {
        request.method() == Method::DELETE
            && request
                .url()
                .ends_with(&format!("/api/servers/{}/backup/{}", setup.server.uuid, backup.uuid))
    });
    assert!(Backup::find(backup.id).await?.is_none());
    assert_eq!(
        events().await?,
        ["server:backup.lock", "server:backup.unlock", "server:backup.delete"]
    );

    // A failed backup can't be locked.
    let failed = create!(Backup::factory() { server: &setup.server, is_successful: false }).await?;
    app.put(url(&setup.server, &format!("/{}/lock", failed.uuid)))
        .acting_as(&setup.owner)
        .await
        .assert_status(409);

    Ok(())
}

#[laravel::test]
async fn a_backup_wings_no_longer_has_is_still_removed(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let _http = client::fake().with("*/backup/*", 404);
    let backup = create!(Backup::factory() { server: &setup.server }).await?;

    app.delete(url(&setup.server, &format!("/{}", backup.uuid)))
        .acting_as(&setup.owner)
        .await
        .assert_no_content();
    assert!(Backup::find(backup.id).await?.is_none());

    Ok(())
}

#[derive(serde::Deserialize)]
struct BackupClaims {
    scope: String,
    user_uuid: String,
    server_uuid: String,
    backup_uuid: String,
    iat: i64,
    exp: i64,
}

#[laravel::test]
async fn finished_backups_download_from_wings(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let pending = create!(Backup::factory() {
        server: &setup.server,
        completed_at: None::<Timestamp>,
        is_successful: false,
    })
    .await?;
    let done = create!(Backup::factory() { server: &setup.server }).await?;

    app.get(url(&setup.server, &format!("/{}/download", pending.uuid)))
        .acting_as(&setup.owner)
        .await
        .assert_status(409);

    let response = app
        .get(url(&setup.server, &format!("/{}/download", done.uuid)))
        .acting_as(&setup.owner)
        .await
        .assert_ok()
        .json();
    let download = response["url"].as_str().unwrap();
    assert!(download.starts_with("https://node.example.com:8080/download/backup?token="));
    let token = download.split("token=").nth(1).unwrap();
    let validation = Validation {
        validate_aud: false,
        ..Validation::default()
    };
    let key = DecodingKey::from_secret(setup.node.daemon_token.as_str().as_bytes()).unwrap();
    let claims = decode::<BackupClaims>(token, &key, &validation).unwrap().claims;
    assert_eq!(claims.scope, "backup-download");
    assert_eq!(claims.backup_uuid, done.uuid.to_string());
    assert_eq!(claims.server_uuid, setup.server.uuid.to_string());
    assert_eq!(claims.user_uuid, setup.owner.uuid.to_string());
    assert_eq!(claims.exp - claims.iat, 899);

    Ok(())
}

#[laravel::test]
async fn restoring_locks_the_server_until_wings_finishes(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let http = client::fake().with("*/restore", 204);
    let backup = create!(Backup::factory() { server: &setup.server }).await?;

    app.post(url(&setup.server, &format!("/{}/restore", backup.uuid)))
        .acting_as(&setup.owner)
        .json(json!({ "truncate": true }))
        .await
        .assert_no_content();
    http.assert_sent(|request| {
        request.url().ends_with(&format!(
            "/api/servers/{}/backup/{}/restore",
            setup.server.uuid, backup.uuid
        )) && request.json::<serde_json::Value>().ok()
            == Some(json!({ "adapter": "wings", "truncate_directory": true, "download_url": "" }))
    });
    let server = Server::find_or_fail(setup.server.id).await?;
    assert_eq!(server.status, Some(ServerStatus::RestoringBackup));
    // The server can't be used meanwhile.
    app.get(url(&setup.server, ""))
        .acting_as(&setup.owner)
        .await
        .assert_status(409);

    app.post(format!("/api/remote/backups/{}/restore", backup.uuid))
        .token(wings_token(&setup.node))
        .json(json!({ "successful": true }))
        .await
        .assert_no_content();
    let server = Server::find_or_fail(setup.server.id).await?;
    assert_eq!(server.status, None);
    assert_eq!(
        events().await?,
        ["server:backup.restore", "server:backup.restore-complete"]
    );
    assert!(reload(&backup).await?.is_complete());

    Ok(())
}

#[laravel::test]
async fn a_restore_wings_refuses_leaves_the_server_usable(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let _http = client::fake().with("*/restore", client::failed_connection());
    let backup = create!(Backup::factory() { server: &setup.server }).await?;

    app.post(url(&setup.server, &format!("/{}/restore", backup.uuid)))
        .acting_as(&setup.owner)
        .json(json!({ "truncate": false }))
        .await
        .assert_status(502);
    assert_eq!(Server::find_or_fail(setup.server.id).await?.status, None);

    Ok(())
}

#[laravel::test]
async fn subusers_need_the_backup_permissions(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let _http = client::fake().with("*/backup", 204);
    let helper = User::factory().create().await?;
    create!(Subuser {
        user_id: helper.id,
        server_id: setup.server.id,
        permissions: Json(vec![Permission::WebsocketConnect, Permission::BackupRead]),
    })
    .await?;
    let backup = create!(Backup::factory() { server: &setup.server }).await?;

    app.get(url(&setup.server, ""))
        .acting_as(&helper)
        .await
        .assert_ok()
        .assert_json_path("0.uuid", backup.uuid.to_string());
    app.post(url(&setup.server, ""))
        .acting_as(&helper)
        .json(json!({}))
        .await
        .assert_status(403);
    for path in ["/download", "/lock"] {
        let path = url(&setup.server, &format!("/{}{path}", backup.uuid));
        let response = if path.ends_with("lock") {
            app.put(path).acting_as(&helper).await
        } else {
            app.get(path).acting_as(&helper).await
        };
        response.assert_status(403);
    }

    Ok(())
}
