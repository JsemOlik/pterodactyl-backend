use app::models::{ActivityLog, Allocation, Node, Server, ServerStatus, SshKey, User};
use laravel::model::create;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;

const ED25519: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAILMEiC0c0aF6tmfJRMqJiF7RCM/jOEW4x65VGrKQ8589 laptop";
const OTHER_KEY: &str = "ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBPTaddjFrrTj7fIjcDxWfbuTMLEPt993NDaUUSrRvJ4Krgw3SSWjwyF4JSDPOOoKs9q88Lyb+Etqk4MFV+++V5s=";

fn wings_token(node: &Node) -> String {
    format!("{}.{}", node.daemon_token_id, node.daemon_token.as_str())
}

struct Setup {
    owner: User,
    node: Node,
    server: Server,
}

/// A server owned by `first.last`, a username with a dot in it.
async fn setup() -> laravel::Result<Setup> {
    let owner = create!(User::factory() { username: "first.last" }).await?;
    let node = Node::factory().create().await?;
    let allocation = create!(Allocation::factory() { node: &node }).await?;
    let server = create!(Server::factory() { node: &node, allocation: &allocation, owner: &owner }).await?;

    Ok(Setup { owner, node, server })
}

async fn sftp(app: &Application, node: &Node, body: serde_json::Value) -> TestResponse {
    app.post("/api/remote/sftp/auth")
        .token(wings_token(node))
        .header("accept", "application/json")
        .json(body)
        .await
}

#[laravel::test]
async fn owners_sign_in_with_their_password(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;

    for server in [setup.server.uuid.to_string(), setup.server.short_id.clone()] {
        sftp(
            &app,
            &setup.node,
            json!({ "type": "password", "username": format!("First.Last.{server}"), "password": "password", "ip": "203.0.113.9" }),
        )
        .await
        .assert_ok()
        .assert_exact_json(json!({
            "user": setup.owner.uuid,
            "server": setup.server.uuid,
            "permissions": ["*"],
        }));
    }

    sftp(
        &app,
        &setup.node,
        json!({ "username": format!("first.last.{}", setup.server.short_id), "password": "wrong" }),
    )
    .await
    .assert_forbidden();
    let failure = ActivityLog::query().first().await?.expect("the failure is logged");
    assert_eq!(failure.event, "auth:sftp.fail");
    assert_eq!(failure.properties, json!({ "method": "password" }));

    Ok(())
}

#[laravel::test]
async fn keys_sign_in_when_the_user_added_them(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let key = SshKey::parse(ED25519).unwrap();
    create!(SshKey {
        user_id: setup.owner.id,
        name: "Laptop",
        fingerprint: key.fingerprint,
        public_key: key.public_key,
    })
    .await?;
    let username = format!("first.last.{}", setup.server.short_id);

    sftp(
        &app,
        &setup.node,
        json!({ "type": "public_key", "username": &username, "password": ED25519 }),
    )
    .await
    .assert_ok();
    sftp(
        &app,
        &setup.node,
        json!({ "type": "public_key", "username": &username, "password": OTHER_KEY }),
    )
    .await
    .assert_forbidden();

    // Wings asks once per offered key, so keys that don't match don't lock the account...
    for _ in 0..5 {
        sftp(
            &app,
            &setup.node,
            json!({ "type": "public_key", "username": &username, "password": OTHER_KEY }),
        )
        .await
        .assert_forbidden();
    }
    sftp(
        &app,
        &setup.node,
        json!({ "type": "public_key", "username": &username, "password": ED25519 }),
    )
    .await
    .assert_ok();
    // ...and they aren't logged either.
    assert_eq!(ActivityLog::query().count().await?, 0);

    Ok(())
}

#[laravel::test]
async fn wrong_passwords_lock_the_login(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let username = format!("first.last.{}", setup.server.short_id);

    for _ in 0..3 {
        sftp(&app, &setup.node, json!({ "username": &username, "password": "wrong" }))
            .await
            .assert_forbidden();
    }
    sftp(
        &app,
        &setup.node,
        json!({ "username": &username, "password": "password" }),
    )
    .await
    .assert_status(429);

    Ok(())
}

#[laravel::test]
async fn only_people_with_access_get_in(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let stranger = create!(User::factory() { username: "stranger" }).await?;
    let admin = create!(User::factory().admin() { username: "boss" }).await?;
    let other_node = Node::factory().create().await?;

    sftp(
        &app,
        &setup.node,
        json!({ "username": format!("stranger.{}", setup.server.short_id), "password": "password" }),
    )
    .await
    .assert_forbidden()
    .assert_json_path(
        "message",
        json!("You do not have permission to access SFTP for this server."),
    );
    let denied = ActivityLog::query().first().await?.unwrap();
    assert_eq!(
        (denied.event.as_str(), denied.actor_id),
        ("server:sftp.denied", Some(stranger.id))
    );

    let permissions = sftp(
        &app,
        &setup.node,
        json!({ "username": format!("boss.{}", setup.server.short_id), "password": "password" }),
    )
    .await
    .assert_ok()
    .json();
    assert_eq!(permissions["user"], json!(admin.uuid));
    assert_eq!(permissions["permissions"][0], "*");
    assert!(
        permissions["permissions"]
            .as_array()
            .unwrap()
            .contains(&json!("admin.websocket.install"))
    );

    // A node only signs people in to its own servers.
    sftp(
        &app,
        &other_node,
        json!({ "username": format!("first.last.{}", setup.server.short_id), "password": "password" }),
    )
    .await
    .assert_forbidden();

    sftp(
        &app,
        &setup.node,
        json!({ "username": "first-last", "password": "password" }),
    )
    .await
    .assert_status(400);

    Server::query()
        .filter(Server::id.eq(setup.server.id))
        .update()
        .status(Some(ServerStatus::Suspended))
        .await?;
    sftp(
        &app,
        &setup.node,
        json!({ "username": format!("first.last.{}", setup.server.short_id), "password": "password" }),
    )
    .await
    .assert_conflict();

    Ok(())
}

#[laravel::test]
async fn wings_reports_activity_for_its_servers(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let other_node = Node::factory().create().await?;
    let other_allocation = create!(Allocation::factory() { node: &other_node }).await?;
    let elsewhere =
        create!(Server::factory() { node: &other_node, allocation: &other_allocation, owner: &setup.owner }).await?;

    app.post("/api/remote/activity")
        .token(wings_token(&setup.node))
        .header("accept", "application/json")
        .json(json!({ "data": [
            {
                "user": setup.owner.uuid,
                "server": setup.server.uuid,
                "event": "server:sftp.write",
                "metadata": { "files": ["/server.properties"] },
                "ip": "203.0.113.9",
                "timestamp": "2026-12-16T10:00:00.123456Z",
            },
            {
                "user": null,
                "server": setup.server.uuid,
                "event": "server:console.command",
                "metadata": { "command": "say hi" },
                "timestamp": "yesterday",
            },
            // Not a server event, and a server on another node: both dropped.
            { "server": setup.server.uuid, "event": "auth:success", "metadata": null, "timestamp": "2026-12-16T10:00:00Z" },
            { "server": elsewhere.uuid, "event": "server:sftp.write", "metadata": {}, "timestamp": "2026-12-16T10:00:00Z" },
        ]}))
        .await
        .assert_no_content();

    let feed = app
        .get(format!("/api/v1/servers/{}/activity", setup.server.short_id))
        .acting_as(&setup.owner)
        .await
        .assert_ok()
        .json();
    assert_eq!(feed["total"], 2);
    // The unreadable timestamp is replaced by now, so it sorts first.
    let command = &feed["data"][0];
    assert_eq!(command["event"], "server:console.command");
    assert_eq!(command["ip"], "127.0.0.1");
    assert_eq!(command["actor"], json!(null));
    assert_eq!(
        command["properties"],
        json!({ "command": "say hi", "original_timestamp": "yesterday" })
    );
    let write = &feed["data"][1];
    assert_eq!(write["event"], "server:sftp.write");
    assert_eq!(write["ip"], "203.0.113.9");
    assert_eq!(write["actor"]["username"], "first.last");
    assert!(write["created_at"].as_str().unwrap().starts_with("2026-12-16T10:00:00"));

    app.get(format!(
        "/api/v1/servers/{}/activity?event=server:sftp.write",
        setup.server.short_id
    ))
    .acting_as(&setup.owner)
    .await
    .assert_json_path("total", json!(1));

    let stranger = User::factory().create().await?;
    app.get(format!("/api/v1/servers/{}/activity", setup.server.short_id))
        .acting_as(&stranger)
        .await
        .assert_not_found();

    Ok(())
}

#[laravel::test]
async fn databases_reject_sftp_even_for_the_owner(app: Application) -> laravel::Result<()> {
    use app::models::{Egg, EggKind};
    use laravel::model::update;
    let setup = setup().await?;
    let mut egg = Egg::find_or_fail(setup.server.egg_id).await?;
    update!(egg {
        kind: EggKind::Database
    })
    .await?;
    sftp(&app,&setup.node,json!({"type":"password","username":format!("first.last.{}",setup.server.short_id),"password":"password","ip":"203.0.113.9"})).await.assert_forbidden();
    Ok(())
}
