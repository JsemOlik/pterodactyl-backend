use app::jobs::RevokeServerAccess;
use app::mail::{Branded, SubuserInvitation};
use app::models::{ActivityLog, Allocation, Node, Server, Subuser, User};
use app::permissions::Permission;
use jsonwebtoken::{DecodingKey, Validation, decode};
use laravel::db::Json;
use laravel::http::client;
use laravel::mail;
use laravel::model::create;
use laravel::queue;
use laravel::testing::prelude::*;

struct Setup {
    owner: User,
    node: Node,
    server: Server,
}

async fn setup() -> laravel::Result<Setup> {
    let owner = User::factory().create().await?;
    let node = create!(Node::factory() { fqdn: "node.example.com", daemon_listen: 8080 }).await?;
    let allocation = create!(Allocation::factory() { node: &node }).await?;
    let server =
        create!(Server::factory() { node: &node, allocation: &allocation, owner: &owner, name: "Survival" }).await?;

    Ok(Setup { owner, node, server })
}

async fn subuser(server: &Server, user: &User, permissions: &[Permission]) -> laravel::Result<Subuser> {
    create!(Subuser {
        user_id: user.id,
        server_id: server.id,
        permissions: Json(permissions.to_vec()),
    })
    .await
}

fn url(server: &Server, path: &str) -> String {
    format!("/api/v1/servers/{}{path}", server.short_id)
}

#[laravel::test]
async fn owners_add_people_who_have_an_account(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let helper = create!(User::factory() { email: "helper@example.com" }).await?;
    let mail = mail::fake();

    app.post(url(&setup.server, "/users"))
        .acting_as(&setup.owner)
        .json(json!({ "email": "Helper@Example.com", "permissions": ["control.console", "control.console", "file.read"] }))
        .await
        .assert_created()
        .assert_json_path("uuid", json!(helper.uuid))
        .assert_json_path("permissions", json!(["websocket.connect", "control.console", "file.read"]));
    // Only people who had no account are emailed.
    mail.assert_nothing_sent();

    app.get(url(&setup.server, "/users"))
        .acting_as(&setup.owner)
        .await
        .assert_ok()
        .assert_json_path("0.email", json!("helper@example.com"));

    let entry = ActivityLog::query().first().await?.unwrap();
    assert_eq!(entry.event, "server:subuser.create");
    assert_eq!(entry.properties["email"], "helper@example.com");

    // The same person twice, or the owner, is turned away.
    for email in ["helper@example.com", setup.owner.email.as_str()] {
        app.post(url(&setup.server, "/users"))
            .acting_as(&setup.owner)
            .json(json!({ "email": email, "permissions": ["file.read"] }))
            .await
            .assert_invalid(&["email"]);
    }

    Ok(())
}

#[laravel::test]
async fn people_without_an_account_are_invited(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let mail = mail::fake();

    let created = app
        .post(url(&setup.server, "/users"))
        .acting_as(&setup.owner)
        .json(json!({ "email": "_new.person+mc@example.com", "permissions": ["file.read"] }))
        .await
        .assert_created()
        .json();

    let user = User::first_where(User::email.eq("_new.person+mc@example.com"))
        .await?
        .unwrap();
    assert_eq!(created["uuid"], json!(user.uuid));
    assert!(user.username.starts_with("new.personmc"), "username {}", user.username);
    mail.assert_queued_where::<Branded<SubuserInvitation>>(|queued| {
        queued.has_to("_new.person+mc@example.com")
            && queued.subject() == "You've been added to Survival"
            && queued.mailable().mail.url.contains("/password/reset/")
    });

    Ok(())
}

#[laravel::test]
async fn subusers_get_only_what_they_were_given(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let helper = User::factory().create().await?;
    subuser(
        &setup.server,
        &helper,
        &[Permission::WebsocketConnect, Permission::ControlConsole],
    )
    .await?;
    let _http = client::fake().with("*/commands", 204).with("*/power", 202);

    let list = app.get("/api/v1/servers").acting_as(&helper).await.assert_ok().json();
    assert_eq!(list["total"], 1);
    assert_eq!(list["data"][0]["is_owner"], false);
    assert_eq!(
        list["data"][0]["permissions"],
        json!(["websocket.connect", "control.console"])
    );

    app.post(url(&setup.server, "/command"))
        .acting_as(&helper)
        .json(json!({ "command": "say hi" }))
        .await
        .assert_no_content();
    app.post(url(&setup.server, "/power"))
        .acting_as(&helper)
        .json(json!({ "signal": "stop" }))
        .await
        .assert_forbidden();
    app.get(url(&setup.server, "/users"))
        .acting_as(&helper)
        .await
        .assert_forbidden();

    // The console token carries the subuser's permissions, not everything.
    let token = app
        .get(url(&setup.server, "/websocket"))
        .acting_as(&helper)
        .await
        .assert_ok()
        .json();
    let validation = Validation {
        validate_aud: false,
        ..Validation::default()
    };
    let key = DecodingKey::from_secret(setup.node.daemon_token.as_str().as_bytes()).unwrap();
    let claims = decode::<serde_json::Value>(token["token"].as_str().unwrap(), &key, &validation)
        .unwrap()
        .claims;
    assert_eq!(claims["permissions"], json!(["websocket.connect", "control.console"]));

    let stranger = User::factory().create().await?;
    app.get(url(&setup.server, ""))
        .acting_as(&stranger)
        .await
        .assert_not_found();

    Ok(())
}

#[laravel::test]
async fn subusers_only_hand_out_what_they_hold(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let manager = User::factory().create().await?;
    subuser(
        &setup.server,
        &manager,
        &[Permission::UserCreate, Permission::UserUpdate, Permission::FileRead],
    )
    .await?;
    let other = create!(User::factory() { email: "other@example.com" }).await?;
    let _mail = mail::fake();
    let _queue = queue::fake();

    app.post(url(&setup.server, "/users"))
        .acting_as(&manager)
        .json(json!({ "email": "other@example.com", "permissions": ["file.read", "file.delete"] }))
        .await
        .assert_forbidden();
    app.post(url(&setup.server, "/users"))
        .acting_as(&manager)
        .json(json!({ "email": "other@example.com", "permissions": ["file.read"] }))
        .await
        .assert_created();

    // Nobody changes their own access.
    app.patch(url(&setup.server, &format!("/users/{}", manager.uuid)))
        .acting_as(&manager)
        .json(json!({ "permissions": ["file.read", "file.delete"] }))
        .await
        .assert_forbidden();
    app.patch(url(&setup.server, &format!("/users/{}", other.uuid)))
        .acting_as(&manager)
        .json(json!({ "permissions": ["control.stop"] }))
        .await
        .assert_forbidden();

    app.post(url(&setup.server, "/users"))
        .acting_as(&setup.owner)
        .json(json!({ "email": "x@example.com", "permissions": ["not.a.permission"] }))
        .await
        .assert_unprocessable();

    Ok(())
}

#[laravel::test]
async fn changes_and_removals_close_open_sessions(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let helper = User::factory().create().await?;
    subuser(
        &setup.server,
        &helper,
        &[Permission::WebsocketConnect, Permission::FileRead],
    )
    .await?;
    let queue = queue::fake();
    let path = url(&setup.server, &format!("/users/{}", helper.uuid));

    // The same set, in another order, changes nothing.
    app.patch(&path)
        .acting_as(&setup.owner)
        .json(json!({ "permissions": ["file.read"] }))
        .await
        .assert_ok();
    queue.assert_nothing_pushed();

    app.patch(&path)
        .acting_as(&setup.owner)
        .json(json!({ "permissions": ["file.read", "file.sftp"] }))
        .await
        .assert_ok()
        .assert_json_path("permissions", json!(["websocket.connect", "file.read", "file.sftp"]));
    queue.assert_pushed_where::<RevokeServerAccess>(|job| job.user == helper.uuid && job.server_id == setup.server.id);
    let entry = ActivityLog::query().first().await?.unwrap();
    assert_eq!(entry.event, "server:subuser.update");
    assert_eq!(
        entry.properties["new"],
        json!(["websocket.connect", "file.read", "file.sftp"])
    );

    app.delete(&path).acting_as(&setup.owner).await.assert_no_content();
    queue.assert_pushed_times::<RevokeServerAccess>(2);
    app.get(url(&setup.server, ""))
        .acting_as(&helper)
        .await
        .assert_not_found();
    app.get(&path).acting_as(&setup.owner).await.assert_not_found();

    Ok(())
}

#[laravel::test]
async fn revoking_tells_wings_to_disconnect_the_user(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let helper = User::factory().create().await?;
    let http = client::fake().with("*/api/deauthorize-user", 204);

    app.job(RevokeServerAccess {
        user: helper.uuid,
        server_id: setup.server.id,
    })
    .await
    .assert_succeeded();
    http.assert_sent(|request| {
        request.url() == "https://node.example.com:8080/api/deauthorize-user"
            && request.data() == json!({ "user": helper.uuid, "servers": [setup.server.uuid] })
    });

    Ok(())
}

#[laravel::test]
async fn subusers_use_sftp_when_allowed(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let helper = create!(User::factory() { username: "helper" }).await?;
    let sftp = |permissions: &'static [Permission]| {
        let setup = &setup;
        let helper = &helper;
        let app = &app;
        async move {
            Subuser::query()
                .filter(Subuser::user_id.eq(helper.id))
                .delete()
                .await
                .unwrap();
            subuser(&setup.server, helper, permissions).await.unwrap();
            app.post("/api/remote/sftp/auth")
                .token(format!(
                    "{}.{}",
                    setup.node.daemon_token_id,
                    setup.node.daemon_token.as_str()
                ))
                .header("accept", "application/json")
                .json(json!({ "username": format!("helper.{}", setup.server.short_id), "password": "password" }))
                .await
        }
    };

    sftp(&[Permission::FileSftp, Permission::FileRead])
        .await
        .assert_ok()
        .assert_json_path("permissions", json!(["file.sftp", "file.read"]));
    sftp(&[Permission::FileRead]).await.assert_forbidden();

    Ok(())
}
