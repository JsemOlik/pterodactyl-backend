use app::models::User;
use laravel::testing::prelude::*;

#[laravel::test]
async fn sign_ins_and_failures_show_up_in_the_feed(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;

    app.post("/api/v1/auth/login")
        .json(json!({ "user": user.username, "password": "wrong-password" }))
        .await
        .assert_unprocessable();
    app.post("/api/v1/auth/login")
        .json(json!({ "user": user.username, "password": "password" }))
        .await
        .assert_ok();

    let feed = app.get("/api/v1/account/activity").acting_as(&user).await;
    feed.assert_ok()
        .assert_json_path("total", json!(2))
        .assert_json_path("data.0.event", json!("auth:success"))
        .assert_json_path("data.0.actor.username", json!(user.username))
        .assert_json_path("data.0.ip", json!("127.0.0.1"))
        .assert_json_path("data.1.event", json!("auth:fail"))
        .assert_json_path("data.1.actor", json!(null));

    Ok(())
}

#[laravel::test]
async fn email_changes_record_the_old_and_new_address(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    let old = user.email.clone();

    app.put("/api/v1/account/email")
        .acting_as(&user)
        .json(json!({ "email": "changed@example.com", "password": "password" }))
        .await
        .assert_ok();

    app.get("/api/v1/account/activity")
        .acting_as(&user)
        .await
        .assert_json_path("data.0.event", json!("user:account.email-changed"))
        .assert_json_path("data.0.properties", json!({ "old": old, "new": "changed@example.com" }));

    Ok(())
}

#[laravel::test]
async fn users_only_see_their_own_activity(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    let other = User::factory().create().await?;

    app.post("/api/v1/auth/login")
        .json(json!({ "user": other.username, "password": "password" }))
        .await
        .assert_ok();

    app.get("/api/v1/account/activity")
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_json_path("total", json!(0));

    Ok(())
}

#[laravel::test]
async fn the_feed_is_paginated(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    for _ in 0..3 {
        app.post("/api/v1/auth/login")
            .json(json!({ "user": user.username, "password": "password" }))
            .await
            .assert_ok();
    }

    app.get("/api/v1/account/activity?per_page=2&page=2")
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_json_path("total", json!(3))
        .assert_json_path("last_page", json!(2))
        .assert_json_path("per_page", json!(2));

    Ok(())
}
