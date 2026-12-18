use app::models::{ActivityLog, Passkey, User};
use app::two_factor;
use laravel::db::Json;
use laravel::model::{create, update};
use laravel::testing::prelude::*;

/// A credential Chromium's virtual authenticator made against the dev panel, as the panel stores it.
fn stored_credential() -> webauthn_rs::prelude::Passkey {
    serde_json::from_str(include_str!("fixtures/passkey.json")).unwrap()
}

async fn passkey_for(user: &User, name: &str) -> laravel::Result<Passkey> {
    let credential = stored_credential();
    create!(Passkey {
        user_id: user.id,
        name,
        credential_id: hex::encode(credential.cred_id()),
        credential: Json(credential),
        last_used_at: None,
    })
    .await
}

/// A browser's answer in the right shape, signed by nothing the panel knows.
fn bogus_answer() -> serde_json::Value {
    json!({
        "id": "AAAA",
        "rawId": "AAAA",
        "type": "public-key",
        "response": {
            "authenticatorData": "AAAA",
            "clientDataJSON": "AAAA",
            "signature": "AAAA",
            "userHandle": "AAAA"
        },
        "extensions": {}
    })
}

#[laravel::test]
async fn adding_a_passkey_needs_the_password(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;

    app.post("/api/v1/account/passkeys/options")
        .acting_as(&user)
        .json(json!({ "password": "wrong" }))
        .await
        .assert_invalid(&["password"]);

    let options = app
        .post("/api/v1/account/passkeys/options")
        .acting_as(&user)
        .json(json!({ "password": "password" }))
        .await
        .assert_ok()
        .json();
    let public_key = &options["public_key"];
    assert!(public_key["challenge"].is_string());
    assert_eq!(public_key["rp"]["id"], json!("localhost"));
    assert_eq!(public_key["user"]["name"], json!(user.username));
    // Discoverable, so it can sign in without a username.
    assert_eq!(public_key["authenticatorSelection"]["residentKey"], json!("required"));
    assert_eq!(
        public_key["authenticatorSelection"]["userVerification"],
        json!("required")
    );

    Ok(())
}

#[laravel::test]
async fn a_passkey_is_only_added_from_a_started_ceremony(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;

    app.post("/api/v1/account/passkeys")
        .acting_as(&user)
        .json(json!({ "name": "Laptop", "credential": bogus_answer() }))
        .await
        .assert_invalid(&["credential"]);

    let started = app
        .post("/api/v1/account/passkeys/options")
        .acting_as(&user)
        .json(json!({ "password": "password" }))
        .await;
    app.post("/api/v1/account/passkeys")
        .acting_as(&user)
        .with_cookies_from(&started)
        .json(json!({ "name": "Laptop", "credential": { "id": "AAAA", "type": "public-key" } }))
        .await
        .assert_invalid(&["credential"]);
    assert_eq!(Passkey::query().count().await?, 0);

    Ok(())
}

#[laravel::test]
async fn passkeys_are_listed_and_removed(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    let stranger = User::factory().create().await?;
    let passkey = passkey_for(&user, "MacBook").await?;

    app.get("/api/v1/account/passkeys")
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_json_path("0.name", json!("MacBook"))
        .assert_json_path("0.last_used_at", json!(null));
    app.get("/api/v1/account/passkeys")
        .acting_as(&stranger)
        .await
        .assert_ok()
        .assert_json(json!([]));

    app.delete(format!("/api/v1/account/passkeys/{}", passkey.id))
        .acting_as(&stranger)
        .await
        .assert_not_found();
    app.delete(format!("/api/v1/account/passkeys/{}", passkey.id))
        .acting_as(&user)
        .await
        .assert_no_content();
    assert_eq!(Passkey::query().count().await?, 0);
    assert!(
        ActivityLog::query()
            .filter(ActivityLog::event.eq("user:passkey.delete"))
            .exists()
            .await?
    );

    Ok(())
}

#[laravel::test]
async fn passwordless_sign_in_starts_without_a_username(app: Application) -> laravel::Result<()> {
    let options = app.post("/api/v1/auth/login/passkey/options").await.assert_ok().json();
    assert!(options["public_key"]["challenge"].is_string());
    assert_eq!(options["public_key"]["rpId"], json!("localhost"));
    assert!(
        options["public_key"]
            .get("allowCredentials")
            .is_none_or(|list| list.as_array().is_none_or(Vec::is_empty))
    );

    Ok(())
}

#[laravel::test]
async fn an_unverified_passkey_does_not_sign_in(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    passkey_for(&user, "MacBook").await?;

    // No challenge was asked for.
    app.post("/api/v1/auth/login/passkey")
        .json(json!({ "credential": bogus_answer() }))
        .await
        .assert_invalid(&["credential"])
        .assert_guest();

    let started = app.post("/api/v1/auth/login/passkey/options").await;
    app.post("/api/v1/auth/login/passkey")
        .with_cookies_from(&started)
        .json(json!({ "credential": bogus_answer() }))
        .await
        .assert_unprocessable()
        .assert_guest();

    Ok(())
}

#[laravel::test]
async fn the_second_factor_step_offers_a_passkey_to_those_who_have_one(app: Application) -> laravel::Result<()> {
    let mut user = User::factory().create().await?;
    update!(user {
        totp_secret: two_factor::new_secret(),
        totp_enabled_at: laravel::now()
    })
    .await?;
    let login = || {
        app.post("/api/v1/auth/login")
            .json(json!({ "user": user.username, "password": "password" }))
    };

    login()
        .await
        .assert_ok()
        .assert_json_path("passkey_available", json!(false));
    passkey_for(&user, "Phone").await?;
    let pending = login().await;
    pending
        .assert_ok()
        .assert_json_path("two_factor_required", json!(true))
        .assert_json_path("passkey_available", json!(true));

    // Nothing to check.
    app.post("/api/v1/auth/login/checkpoint")
        .with_cookies_from(&pending)
        .json(json!({}))
        .await
        .assert_invalid(&["code"]);

    // A passkey answer that doesn't verify.
    let started = app
        .post("/api/v1/auth/login/passkey/options")
        .with_cookies_from(&pending)
        .await;
    app.post("/api/v1/auth/login/checkpoint")
        .with_cookies_from(&started)
        .json(json!({ "passkey": bogus_answer() }))
        .await
        .assert_invalid(&["passkey"])
        .assert_guest();

    Ok(())
}
