use app::mail::{AccountCreated, Branded};
use app::models::{RecoveryCode, Server, User};
use laravel::mail;
use laravel::model::{create, update};
use laravel::testing::prelude::*;

#[laravel::test]
async fn admins_make_users_who_choose_or_are_given_a_password(app: Application) -> laravel::Result<()> {
    let mail = mail::fake();
    let admin = User::factory().admin().create().await?;

    app.post("/api/v1/admin/users")
        .acting_as(&admin)
        .json(json!({ "username": "Bea.Buyer", "email": "BEA@example.com", "name": "Bea Buyer" }))
        .await
        .assert_created()
        .assert_json_path("username", json!("bea.buyer"))
        .assert_json_path("email", json!("bea@example.com"))
        .assert_json_path("root_admin", json!(false))
        .assert_json_path("servers_count", json!(0));
    mail.assert_queued_where::<Branded<AccountCreated>>(|queued| {
        queued.has_to("bea@example.com") && queued.mailable().mail.choose_password
    });

    app.post("/api/v1/admin/users")
        .acting_as(&admin)
        .json(json!({
            "username": "ops", "email": "ops@example.com", "name": "Ops",
            "password": "correct horse battery", "root_admin": true
        }))
        .await
        .assert_created()
        .assert_json_path("root_admin", json!(true));
    app.post("/api/v1/auth/login")
        .json(json!({ "user": "ops", "password": "correct horse battery" }))
        .await
        .assert_ok();

    Ok(())
}

#[laravel::test]
async fn usernames_and_emails_are_unique_and_well_formed(app: Application) -> laravel::Result<()> {
    let _mail = mail::fake();
    let admin = User::factory().admin().create().await?;

    for body in [
        json!({ "username": admin.username, "email": "new@example.com", "name": "New" }),
        json!({ "username": "new", "email": admin.email, "name": "New" }),
        json!({ "username": "-new", "email": "new@example.com", "name": "New" }),
        json!({ "username": "new", "email": "not an email", "name": "New" }),
        json!({ "username": "new", "email": "new@example.com", "name": "" }),
    ] {
        app.post("/api/v1/admin/users")
            .acting_as(&admin)
            .json(body)
            .await
            .assert_unprocessable();
    }

    Ok(())
}

#[laravel::test]
async fn admins_edit_users_and_a_new_password_works(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let user = User::factory().create().await?;
    let owner_id = user.id;
    Server::factory()
        .state(move |server, _| server.owner_id(owner_id))
        .create()
        .await?;

    app.get(format!("/api/v1/admin/users/{}", user.id))
        .acting_as(&admin)
        .await
        .assert_ok()
        .assert_json_path("servers_count", json!(1))
        .assert_json_path("subuser_count", json!(0));

    app.put(format!("/api/v1/admin/users/{}", user.id))
        .acting_as(&admin)
        .json(json!({
            "username": "renamed", "email": "renamed@example.com", "name": "Re Named",
            "password": "a brand new password", "root_admin": true, "external_id": "  "
        }))
        .await
        .assert_ok()
        .assert_json_path("username", json!("renamed"))
        .assert_json_path("root_admin", json!(true))
        .assert_json_path("external_id", json!(null));
    app.post("/api/v1/auth/login")
        .json(json!({ "user": "renamed", "password": "a brand new password" }))
        .await
        .assert_ok();

    // Without a password, theirs is kept.
    app.put(format!("/api/v1/admin/users/{}", user.id))
        .acting_as(&admin)
        .json(json!({
            "username": "renamed", "email": "renamed@example.com", "name": "Re Named", "root_admin": false
        }))
        .await
        .assert_ok();
    app.post("/api/v1/auth/login")
        .json(json!({ "user": "renamed", "password": "a brand new password" }))
        .await
        .assert_ok();

    Ok(())
}

#[laravel::test]
async fn admins_cannot_lock_themselves_out(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let mine = json!({ "username": admin.username, "email": admin.email, "name": admin.name });

    let mut demote = mine.clone();
    demote["root_admin"] = json!(false);
    app.put(format!("/api/v1/admin/users/{}", admin.id))
        .acting_as(&admin)
        .json(demote)
        .await
        .assert_unprocessable()
        .assert_invalid(&["root_admin"]);

    let mut password = mine.clone();
    password["root_admin"] = json!(true);
    password["password"] = json!("a brand new password");
    app.put(format!("/api/v1/admin/users/{}", admin.id))
        .acting_as(&admin)
        .json(password)
        .await
        .assert_unprocessable()
        .assert_invalid(&["password"]);

    app.delete(format!("/api/v1/admin/users/{}", admin.id))
        .acting_as(&admin)
        .await
        .assert_status(409);

    Ok(())
}

#[laravel::test]
async fn users_who_own_servers_are_not_deleted(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let server = Server::factory().create().await?;
    let idle = User::factory().create().await?;
    create!(RecoveryCode {
        user_id: idle.id,
        code_hash: "hash"
    })
    .await?;

    app.delete(format!("/api/v1/admin/users/{}", server.owner_id))
        .acting_as(&admin)
        .await
        .assert_status(409);
    assert!(User::find(server.owner_id).await?.is_some());

    app.delete(format!("/api/v1/admin/users/{}", idle.id))
        .acting_as(&admin)
        .await
        .assert_no_content();
    assert!(User::find(idle.id).await?.is_none());
    assert!(
        !RecoveryCode::query()
            .filter(RecoveryCode::user_id.eq(idle.id))
            .exists()
            .await?
    );

    Ok(())
}

#[laravel::test]
async fn admins_turn_off_a_users_two_factor(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let mut user = User::factory().create().await?;
    update!(user {
        totp_secret: "JBSWY3DPEHPK3PXP",
        totp_enabled_at: laravel::now()
    })
    .await?;
    create!(RecoveryCode {
        user_id: user.id,
        code_hash: "hash"
    })
    .await?;

    app.delete(format!("/api/v1/admin/users/{}/two-factor", user.id))
        .acting_as(&admin)
        .await
        .assert_no_content();
    let user = User::find_or_fail(user.id).await?;
    assert!(!user.has_two_factor());
    assert!(
        !RecoveryCode::query()
            .filter(RecoveryCode::user_id.eq(user.id))
            .exists()
            .await?
    );

    Ok(())
}

#[laravel::test]
async fn only_admins_manage_users(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    let other = User::factory().create().await?;

    app.post("/api/v1/admin/users")
        .acting_as(&user)
        .json(json!({ "username": "new", "email": "new@example.com", "name": "New" }))
        .await
        .assert_forbidden();
    app.get(format!("/api/v1/admin/users/{}", other.id))
        .acting_as(&user)
        .await
        .assert_forbidden();
    app.delete(format!("/api/v1/admin/users/{}", other.id))
        .acting_as(&user)
        .await
        .assert_forbidden();
    app.delete(format!("/api/v1/admin/users/{}/two-factor", other.id))
        .acting_as(&user)
        .await
        .assert_forbidden();

    Ok(())
}
