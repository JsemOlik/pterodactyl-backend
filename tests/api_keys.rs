use app::models::{ApiKey, KeyKind, User};
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use laravel::time::ToSpan;

async fn create_key(app: &Application, user: &User, body: serde_json::Value) -> String {
    let response = app.post("/api/v1/account/api-keys").acting_as(user).json(body).await;
    response.assert_created();

    response.json()["token"].as_str().unwrap().to_owned()
}

#[laravel::test]
async fn a_key_authenticates_requests_without_a_session(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    let token = create_key(&app, &user, json!({ "description": "CI" })).await;
    assert!(token.starts_with("ptlc_") && token.len() == 48);

    app.get("/api/v1/account")
        .header("authorization", format!("Bearer {token}"))
        .await
        .assert_ok()
        .assert_json_path("uuid", json!(user.uuid));

    let key = ApiKey::first_where(ApiKey::user_id.eq(user.id)).await?.unwrap();
    assert!(key.last_used_at.is_some());

    app.get("/api/v1/account/api-keys")
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_json_path("0.identifier", json!(&token[..16]))
        .assert_json_path("0.description", json!("CI"));

    Ok(())
}

#[laravel::test]
async fn wrong_expired_and_revoked_keys_are_rejected(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    let token = create_key(&app, &user, json!({ "description": "CI" })).await;
    let wrong = format!("{}{}", &token[..16], "x".repeat(32));

    for bad in [wrong.as_str(), "ptlc_short", "not-a-key"] {
        app.get("/api/v1/account")
            .header("authorization", format!("Bearer {bad}"))
            .await
            .assert_unauthorized();
    }

    let mut key = ApiKey::first_where(ApiKey::user_id.eq(user.id)).await?.unwrap();
    update!(key {
        expires_at: laravel::now().checked_sub(1.minute())?
    })
    .await?;
    app.get("/api/v1/account")
        .header("authorization", format!("Bearer {token}"))
        .await
        .assert_unauthorized();

    let fresh = create_key(&app, &user, json!({ "description": "Deploys" })).await;
    app.delete(format!("/api/v1/account/api-keys/{}", &fresh[..16]))
        .acting_as(&user)
        .await
        .assert_no_content();
    app.get("/api/v1/account")
        .header("authorization", format!("Bearer {fresh}"))
        .await
        .assert_unauthorized();

    Ok(())
}

#[laravel::test]
async fn bearer_requests_skip_csrf_but_cannot_touch_account_security(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    let token = create_key(&app, &user, json!({ "description": "CI" })).await;

    let response = app
        .post("/api/v1/auth/logout")
        .header("sec-fetch-site", "cross-site")
        .header("authorization", format!("Bearer {token}"))
        .await;
    response.assert_forbidden();
    assert!(
        response.text().contains("can't be done with an API key"),
        "{}",
        response.text()
    );

    app.get("/api/v1/account/api-keys")
        .header("authorization", format!("Bearer {token}"))
        .await
        .assert_forbidden();

    app.put("/api/v1/account/password")
        .header("authorization", format!("Bearer {token}"))
        .json(json!({ "current_password": "password", "password": "x-new-password", "password_confirmation": "x-new-password" }))
        .await
        .assert_forbidden();

    Ok(())
}

#[laravel::test]
async fn keys_only_work_from_allowed_ips(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    let local = create_key(
        &app,
        &user,
        json!({ "description": "Local", "allowed_ips": ["127.0.0.1"] }),
    )
    .await;
    let remote = create_key(
        &app,
        &user,
        json!({ "description": "Office", "allowed_ips": ["10.0.0.0/8"] }),
    )
    .await;

    app.get("/api/v1/account")
        .header("authorization", format!("Bearer {local}"))
        .await
        .assert_ok();

    app.get("/api/v1/account")
        .header("authorization", format!("Bearer {remote}"))
        .await
        .assert_forbidden();

    app.get("/api/v1/account/activity")
        .acting_as(&user)
        .await
        .assert_json_path("data.0.event", json!("auth:ip-blocked"))
        .assert_json_path("data.0.properties.identifier", json!(&remote[..16]));

    app.get("/api/v1/account/api-keys")
        .acting_as(&user)
        .await
        .assert_json_path("0.allowed_ips", json!(["127.0.0.1/32"]));

    Ok(())
}

#[laravel::test]
async fn creating_a_key_validates_its_settings(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;

    app.post("/api/v1/account/api-keys")
        .acting_as(&user)
        .json(json!({ "description": "Bad", "allowed_ips": ["not-an-ip"] }))
        .await
        .assert_invalid(&["allowed_ips"]);

    app.post("/api/v1/account/api-keys")
        .acting_as(&user)
        .json(json!({ "description": "Old", "expires_at": "2000-01-01T00:00:00Z" }))
        .await
        .assert_invalid(&["expires_at"]);

    for _ in 0..25 {
        let token = ApiKey::generate(KeyKind::Account);
        create!(ApiKey {
            user_id: user.id,
            identifier: token.identifier,
            token_hash: token.token_hash,
            description: "Filler",
            allowed_ips: laravel::db::Json(Vec::<String>::new()),
        })
        .await?;
    }
    app.post("/api/v1/account/api-keys")
        .acting_as(&user)
        .json(json!({ "description": "One too many" }))
        .await
        .assert_invalid_messages(&[("description", "at most 25")]);

    Ok(())
}

#[laravel::test]
async fn users_can_only_revoke_their_own_keys(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    let other = User::factory().create().await?;
    let token = create_key(&app, &user, json!({ "description": "CI" })).await;

    app.delete(format!("/api/v1/account/api-keys/{}", &token[..16]))
        .acting_as(&other)
        .await
        .assert_not_found();

    app.get("/api/v1/account")
        .header("authorization", format!("Bearer {token}"))
        .await
        .assert_ok();

    Ok(())
}

#[laravel::test]
async fn bearer_requests_do_not_start_a_session(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    let token = create_key(&app, &user, json!({ "description": "CI" })).await;

    let response = app
        .get("/api/v1/account")
        .header("authorization", format!("Bearer {token}"))
        .await;
    response.assert_ok();
    assert!(
        response.headers().get_all("set-cookie").iter().next().is_none(),
        "an API key request shouldn't set cookies"
    );

    Ok(())
}
