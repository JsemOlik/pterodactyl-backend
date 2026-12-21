use app::models::{Access, ActivityLog, AdminPermissions, AdminRole, ApiKey, KeyKind, Scopes, User};
use app::settings::{Security, Settings, TwoFactorPolicy};
use app::two_factor;
use laravel::db::Json;
use laravel::model::{create, update};
use laravel::testing::prelude::*;

const HEADER: &str = "x-two-factor-required";

async fn require(two_factor: TwoFactorPolicy) -> laravel::Result<()> {
    Settings::save_security(&Security { two_factor }).await
}

async fn enable(user: &mut User) -> laravel::Result<()> {
    update!(user {
        totp_secret: &two_factor::new_secret(),
        totp_enabled_at: laravel::now()
    })
    .await?;
    Ok(())
}

async fn key(user: &User, kind: KeyKind) -> laravel::Result<String> {
    let token = ApiKey::generate(kind);
    create!(ApiKey {
        user_id: user.id,
        kind: kind,
        identifier: token.identifier,
        token_hash: token.token_hash,
        description: "Test",
        allowed_ips: Json(Vec::<String>::new()),
        scopes: Json(Scopes::full()),
    })
    .await?;
    Ok(token.token)
}

#[laravel::test]
async fn admins_choose_who_needs_it_once_they_have_it(app: Application) -> laravel::Result<()> {
    let mut admin = User::factory().admin().create().await?;
    app.get("/api/v1/admin/settings")
        .acting_as(&admin)
        .await
        .assert_json_path("security.two_factor", json!("optional"));

    let path = "/api/v1/admin/settings/security";
    app.put(path)
        .acting_as(&admin)
        .json(json!({ "two_factor": "everyone" }))
        .await
        .assert_invalid(&["two_factor"]);
    enable(&mut admin).await?;
    app.put(path)
        .acting_as(&admin)
        .json(json!({ "two_factor": "sometimes" }))
        .await
        .assert_status(422);
    app.put(path)
        .acting_as(&admin)
        .json(json!({ "two_factor": "everyone" }))
        .await
        .assert_ok()
        .assert_json_path("security.two_factor", json!("everyone"));

    let logs = ActivityLog::query().get().await?;
    assert_eq!(logs.len(), 1);
    assert_eq!(logs[0].event, "admin:settings.security");

    Ok(())
}

#[laravel::test]
async fn users_without_it_only_reach_their_account(app: Application) -> laravel::Result<()> {
    let mut user = User::factory().create().await?;
    app.get("/api/v1/servers").acting_as(&user).await.assert_ok();
    require(TwoFactorPolicy::Everyone).await?;

    app.get("/api/v1/servers")
        .acting_as(&user)
        .await
        .assert_forbidden()
        .assert_header(HEADER, "1");
    app.get("/api/v1/account")
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_json_path("two_factor_required", json!(true))
        .assert_json_path("two_factor_enabled", json!(false));
    app.post("/api/v1/account/two-factor")
        .acting_as(&user)
        .await
        .assert_ok();
    app.post("/api/v1/auth/logout")
        .acting_as(&user)
        .await
        .assert_no_content();

    enable(&mut user).await?;
    app.get("/api/v1/servers").acting_as(&user).await.assert_ok();
    // It can't be turned off again while it's required.
    app.delete("/api/v1/account/two-factor")
        .acting_as(&user)
        .json(json!({ "password": "password" }))
        .await
        .assert_status(409);
    require(TwoFactorPolicy::Optional).await?;
    app.delete("/api/v1/account/two-factor")
        .acting_as(&user)
        .json(json!({ "password": "password" }))
        .await
        .assert_no_content();
    app.get("/api/v1/servers").acting_as(&user).await.assert_ok();

    Ok(())
}

#[laravel::test]
async fn requiring_it_of_admins_covers_staff_but_not_users(app: Application) -> laravel::Result<()> {
    let root = User::factory().admin().create().await?;
    let user = User::factory().create().await?;
    let staff = User::factory().create().await?;
    let role = create!(AdminRole {
        name: "Support",
        permissions: Json(AdminPermissions {
            users: Access::Read,
            ..AdminPermissions::default()
        }),
    })
    .await?;
    staff.admin_roles().sync(&[role.id]).await?;
    require(TwoFactorPolicy::Admins).await?;

    app.get("/api/v1/servers").acting_as(&user).await.assert_ok();
    app.get("/api/v1/account")
        .acting_as(&user)
        .await
        .assert_json_path("two_factor_required", json!(false));
    for admin in [&root, &staff] {
        app.get("/api/v1/servers").acting_as(admin).await.assert_forbidden();
        app.get("/api/v1/admin/users")
            .acting_as(admin)
            .await
            .assert_forbidden()
            .assert_header(HEADER, "1");
    }

    Ok(())
}

#[laravel::test]
async fn api_keys_follow_the_rule_too(app: Application) -> laravel::Result<()> {
    let mut admin = User::factory().admin().create().await?;
    let account = key(&admin, KeyKind::Account).await?;
    let application = key(&admin, KeyKind::Application).await?;
    require(TwoFactorPolicy::Admins).await?;

    app.get("/api/v1/servers").token(&account).await.assert_forbidden();
    // In the old panel's shape, for the scripts written for it.
    app.get("/api/application/users")
        .token(&application)
        .await
        .assert_status(400)
        .assert_json_path("errors.0.code", json!("TwoFactorAuthRequiredException"));

    enable(&mut admin).await?;
    app.get("/api/v1/servers").token(&account).await.assert_ok();
    app.get("/api/application/users").token(&application).await.assert_ok();

    Ok(())
}
