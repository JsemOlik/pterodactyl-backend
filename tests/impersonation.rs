use app::models::{ActivityLog, Server, User};
use laravel::hash::Password;
use laravel::model::update;
use laravel::testing::prelude::*;

const STOP: &str = "/api/v1/auth/impersonation";

fn start(user: &User) -> String {
    format!("/api/v1/admin/users/{}/impersonation", user.id)
}

async fn server_of(user: &User) -> laravel::Result<Server> {
    let owner_id = user.id;
    Server::factory()
        .state(move |server, _| server.owner_id(owner_id))
        .create()
        .await
}

#[laravel::test]
async fn root_admins_see_the_panel_as_the_user_until_they_stop(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let user = User::factory().create().await?;
    let theirs = server_of(&user).await?;
    let other = server_of(&admin).await?;

    let session = app.post(start(&user)).acting_as(&admin).await;
    session.assert_no_content().assert_authenticated_as(&user);

    app.get("/api/v1/account")
        .with_cookies_from(&session)
        .await
        .assert_ok()
        .assert_json_path("username", json!(user.username))
        .assert_json_path("root_admin", json!(false))
        .assert_json_path("impersonation.admin", json!(admin.username))
        .assert_json_path("impersonation.user_id", json!(user.id));
    app.get(format!("/api/v1/servers/{}", theirs.uuid))
        .with_cookies_from(&session)
        .await
        .assert_ok();
    app.get(format!("/api/v1/servers/{}", other.uuid))
        .with_cookies_from(&session)
        .await
        .assert_not_found();
    app.get("/api/v1/admin/users")
        .with_cookies_from(&session)
        .await
        .assert_forbidden();

    let back = app.delete(STOP).with_cookies_from(&session).await;
    back.assert_no_content().assert_authenticated_as(&admin);
    app.get("/api/v1/account")
        .with_cookies_from(&back)
        .await
        .assert_ok()
        .assert_json_path("username", json!(admin.username))
        .assert_json_path("impersonation", json!(null));
    app.delete(STOP).with_cookies_from(&back).await.assert_conflict();

    let events: Vec<_> = ActivityLog::query()
        .order_by(ActivityLog::id)
        .get()
        .await?
        .into_iter()
        .map(|log| (log.event, log.actor_id))
        .collect();
    assert_eq!(
        events,
        [
            ("admin:user.impersonate".to_owned(), Some(admin.id)),
            ("admin:user.impersonate-stop".to_owned(), Some(admin.id)),
        ]
    );

    Ok(())
}

#[laravel::test]
async fn only_root_admins_start_and_only_as_one_other_user(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let second_admin = User::factory().admin().create().await?;
    let user = User::factory().create().await?;

    app.post(start(&admin)).acting_as(&user).await.assert_forbidden();
    app.post(start(&admin)).acting_as(&admin).await.assert_conflict();

    let session = app.post(start(&second_admin)).acting_as(&admin).await;
    session.assert_no_content();
    app.post(start(&user))
        .with_cookies_from(&session)
        .await
        .assert_conflict();

    Ok(())
}

#[laravel::test]
async fn what_the_admin_does_is_logged_with_their_name(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let user = User::factory().create().await?;
    let server = server_of(&user).await?;
    let session = app.post(start(&user)).acting_as(&admin).await;

    app.patch(format!("/api/v1/servers/{}", server.uuid))
        .with_cookies_from(&session)
        .json(json!({ "name": "Renamed" }))
        .await
        .assert_successful();

    let log = ActivityLog::query()
        .order_by(ActivityLog::id.desc())
        .first_or_fail()
        .await?;
    assert_eq!(log.actor_id, Some(user.id));
    assert_eq!(log.properties["impersonated_by"], json!(admin.username));

    Ok(())
}

#[laravel::test]
async fn sign_in_details_and_keys_are_out_of_reach(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let user = User::factory().admin().create().await?;
    let session = app.post(start(&user)).acting_as(&admin).await;

    for path in [
        "/account/two-factor",
        "/account/passkeys/options",
        "/account/passkeys",
        "/account/ssh-keys",
        "/account/api-keys",
        "/admin/application-keys",
        "/invites/anything/accept",
    ] {
        app.post(format!("/api/v1{path}"))
            .with_cookies_from(&session)
            .json(json!({}))
            .await
            .assert_forbidden();
    }
    for path in ["/account/email", "/account/password", "/account/two-factor"] {
        app.put(format!("/api/v1{path}"))
            .with_cookies_from(&session)
            .json(json!({}))
            .await
            .assert_forbidden();
    }
    app.get("/api/v1/account/api-keys")
        .with_cookies_from(&session)
        .await
        .assert_ok();

    Ok(())
}

#[laravel::test]
async fn it_ends_when_the_admin_loses_access_or_changes_their_password(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;

    let mut demoted = User::factory().admin().create().await?;
    let session = app.post(start(&user)).acting_as(&demoted).await;
    update!(demoted { root_admin: false }).await?;
    app.get("/api/v1/account")
        .with_cookies_from(&session)
        .await
        .assert_unauthorized();

    let mut changed = User::factory().admin().create().await?;
    let session = app.post(start(&user)).acting_as(&changed).await;
    let password = Password::from("a brand new password".to_owned());
    update!(changed { password: &password }).await?;
    app.delete(STOP).with_cookies_from(&session).await.assert_unauthorized();

    Ok(())
}

#[laravel::test]
async fn signing_out_leaves_the_users_own_devices_signed_in(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let user = User::factory().create().await?;
    app.post("/api/v1/auth/login")
        .json(json!({ "user": user.username, "password": "password", "remember": true }))
        .await
        .assert_ok();
    let before = User::find(user.id).await?.and_then(|user| user.remember_token);
    assert!(before.is_some());

    let session = app.post(start(&user)).acting_as(&admin).await;
    app.post("/api/v1/auth/logout")
        .with_cookies_from(&session)
        .await
        .assert_no_content()
        .assert_guest();

    let after = User::find(user.id).await?.and_then(|user| user.remember_token);
    assert!(before == after);

    Ok(())
}
