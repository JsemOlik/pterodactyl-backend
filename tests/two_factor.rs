use app::models::{RecoveryCode, User};
use app::two_factor;
use laravel::model::update;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use laravel::time::ToSpan;

async fn user_with_two_factor() -> laravel::Result<(User, String)> {
    let mut user = User::factory().create().await?;
    let secret = two_factor::new_secret();
    update!(user {
        totp_secret: &secret,
        totp_enabled_at: laravel::now()
    })
    .await?;

    Ok((user, secret))
}

fn current_code(user: &User, secret: &str) -> String {
    let now = laravel::now().timestamp().as_second().unsigned_abs();

    two_factor::authenticator(secret, &user.email, String::new())
        .unwrap()
        .generate(now)
        .to_string()
}

async fn begin_login(app: &Application, user: &User) -> TestResponse {
    app.post("/api/v1/auth/login")
        .json(json!({ "user": user.username, "password": "password" }))
        .await
}

#[laravel::test]
async fn a_correct_password_asks_for_the_second_factor(app: Application) -> laravel::Result<()> {
    let (user, _) = user_with_two_factor().await?;

    begin_login(&app, &user)
        .await
        .assert_ok()
        .assert_json(json!({ "two_factor_required": true, "passkey_available": false, "account": null }))
        .assert_guest();

    Ok(())
}

#[laravel::test]
async fn a_valid_code_finishes_signing_in(app: Application) -> laravel::Result<()> {
    let (user, secret) = user_with_two_factor().await?;
    let login = begin_login(&app, &user).await;

    app.post("/api/v1/auth/login/checkpoint")
        .with_cookies_from(&login)
        .json(json!({ "code": current_code(&user, &secret) }))
        .await
        .assert_ok()
        .assert_json_path("account.uuid", json!(user.uuid))
        .assert_authenticated_as(&user);

    Ok(())
}

#[laravel::test]
async fn a_code_cannot_be_used_twice(app: Application) -> laravel::Result<()> {
    let (user, secret) = user_with_two_factor().await?;
    app.freeze_time();
    let code = current_code(&user, &secret);

    let first = begin_login(&app, &user).await;
    app.post("/api/v1/auth/login/checkpoint")
        .with_cookies_from(&first)
        .json(json!({ "code": code }))
        .await
        .assert_ok();

    let second = begin_login(&app, &user).await;
    app.post("/api/v1/auth/login/checkpoint")
        .with_cookies_from(&second)
        .json(json!({ "code": code }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["code"]);

    Ok(())
}

#[laravel::test]
async fn a_wrong_code_is_rejected(app: Application) -> laravel::Result<()> {
    let (user, _) = user_with_two_factor().await?;
    let login = begin_login(&app, &user).await;

    app.post("/api/v1/auth/login/checkpoint")
        .with_cookies_from(&login)
        .json(json!({ "code": "000000" }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["code"])
        .assert_guest();

    Ok(())
}

#[laravel::test]
async fn recovery_codes_work_once(app: Application) -> laravel::Result<()> {
    let (user, _) = user_with_two_factor().await?;
    let codes = two_factor::regenerate_recovery_codes(&user).await?;
    assert_eq!(codes.len(), 10);

    let first = begin_login(&app, &user).await;
    app.post("/api/v1/auth/login/checkpoint")
        .with_cookies_from(&first)
        .json(json!({ "recovery_code": codes[0].to_uppercase() }))
        .await
        .assert_ok()
        .assert_authenticated_as(&user);

    app.get("/api/v1/account/activity")
        .acting_as(&user)
        .await
        .assert_json_path("data.0.event", json!("auth:checkpoint"))
        .assert_json_path("data.0.properties.method", json!("recovery_code"));

    let second = begin_login(&app, &user).await;
    app.post("/api/v1/auth/login/checkpoint")
        .with_cookies_from(&second)
        .json(json!({ "recovery_code": codes[0] }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["recovery_code"]);

    Ok(())
}

#[laravel::test]
async fn the_checkpoint_needs_a_password_step_first(app: Application) -> laravel::Result<()> {
    let (user, secret) = user_with_two_factor().await?;

    app.post("/api/v1/auth/login/checkpoint")
        .json(json!({ "code": current_code(&user, &secret) }))
        .await
        .assert_unprocessable()
        .assert_invalid_messages(&[("code", "expired")])
        .assert_guest();

    Ok(())
}

#[laravel::test]
async fn a_pending_sign_in_expires_after_five_minutes(app: Application) -> laravel::Result<()> {
    let (user, secret) = user_with_two_factor().await?;
    let login = begin_login(&app, &user).await;

    app.travel(6.minutes());

    app.post("/api/v1/auth/login/checkpoint")
        .with_cookies_from(&login)
        .json(json!({ "code": current_code(&user, &secret) }))
        .await
        .assert_unprocessable()
        .assert_invalid_messages(&[("code", "expired")])
        .assert_guest();

    Ok(())
}

#[laravel::test]
async fn users_can_set_up_two_factor(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;

    let setup = app.post("/api/v1/account/two-factor").acting_as(&user).await;
    setup.assert_ok();
    let secret = setup.json()["secret"].as_str().unwrap().to_owned();
    assert!(
        setup.json()["otpauth_url"]
            .as_str()
            .unwrap()
            .starts_with("otpauth://totp/")
    );
    let user = User::find_or_fail(user.id).await?;

    let enabled = app
        .put("/api/v1/account/two-factor")
        .acting_as(&user)
        .json(json!({ "code": current_code(&user, &secret), "password": "password" }))
        .await;
    enabled.assert_ok();
    assert_eq!(enabled.json()["recovery_codes"].as_array().unwrap().len(), 10);

    let user = User::find_or_fail(user.id).await?;
    assert!(user.has_two_factor());
    app.get("/api/v1/account")
        .acting_as(&user)
        .await
        .assert_json_path("two_factor_enabled", json!(true));

    Ok(())
}

#[laravel::test]
async fn enabling_needs_the_current_password_and_a_valid_code(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    let setup = app.post("/api/v1/account/two-factor").acting_as(&user).await;
    let secret = setup.json()["secret"].as_str().unwrap().to_owned();
    let user = User::find_or_fail(user.id).await?;

    app.put("/api/v1/account/two-factor")
        .acting_as(&user)
        .json(json!({ "code": current_code(&user, &secret), "password": "wrong-password" }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["password"]);

    app.put("/api/v1/account/two-factor")
        .acting_as(&user)
        .json(json!({ "code": "000000", "password": "password" }))
        .await
        .assert_unprocessable()
        .assert_invalid_messages(&[("code", "That code is invalid")]);

    assert!(!User::find_or_fail(user.id).await?.has_two_factor());

    Ok(())
}

#[laravel::test]
async fn setup_cannot_restart_while_enabled(app: Application) -> laravel::Result<()> {
    let (user, _) = user_with_two_factor().await?;

    app.post("/api/v1/account/two-factor")
        .acting_as(&user)
        .await
        .assert_status(409);

    Ok(())
}

#[laravel::test]
async fn users_can_turn_two_factor_off_with_their_password(app: Application) -> laravel::Result<()> {
    let (user, _) = user_with_two_factor().await?;
    two_factor::regenerate_recovery_codes(&user).await?;

    app.delete("/api/v1/account/two-factor")
        .acting_as(&user)
        .json(json!({ "password": "wrong-password" }))
        .await
        .assert_invalid(&["password"]);

    app.delete("/api/v1/account/two-factor")
        .acting_as(&user)
        .json(json!({ "password": "password" }))
        .await
        .assert_no_content();

    assert!(!User::find_or_fail(user.id).await?.has_two_factor());
    assert_eq!(
        RecoveryCode::query()
            .filter(RecoveryCode::user_id.eq(user.id))
            .count()
            .await?,
        0
    );

    Ok(())
}
