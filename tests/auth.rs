use app::models::User;
use laravel::model::create;
use laravel::testing::prelude::*;

#[laravel::test]
async fn users_can_sign_in_with_their_username(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;

    app.post("/api/v1/auth/login")
        .json(json!({ "user": user.username, "password": "password" }))
        .await
        .assert_ok()
        .assert_json_path("two_factor_required", json!(false))
        .assert_json_path("account.uuid", json!(user.uuid))
        .assert_json_path("account.username", json!(user.username))
        .assert_authenticated_as(&user);

    Ok(())
}

#[laravel::test]
async fn users_can_sign_in_with_their_email_in_any_case(app: Application) -> laravel::Result<()> {
    let user = create!(User::factory() { email: "admin@example.com" }).await?;

    app.post("/api/v1/auth/login")
        .json(json!({ "user": " Admin@Example.com ", "password": "password" }))
        .await
        .assert_ok()
        .assert_authenticated_as(&user);

    Ok(())
}

#[laravel::test]
async fn a_wrong_password_is_rejected_on_the_user_field(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;

    app.post("/api/v1/auth/login")
        .json(json!({ "user": user.username, "password": "wrong-password" }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["user"])
        .assert_guest();

    Ok(())
}

#[laravel::test]
async fn unknown_users_get_the_same_error(app: Application) {
    app.post("/api/v1/auth/login")
        .json(json!({ "user": "nobody", "password": "password" }))
        .await
        .assert_unprocessable()
        .assert_invalid_messages(&[("user", "do not match our records")]);
}

#[laravel::test]
async fn repeated_failures_are_throttled(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;

    for _ in 0..5 {
        app.post("/api/v1/auth/login")
            .json(json!({ "user": user.username, "password": "wrong-password" }))
            .await
            .assert_unprocessable();
    }

    app.post("/api/v1/auth/login")
        .json(json!({ "user": user.username, "password": "password" }))
        .await
        .assert_too_many_requests()
        .assert_guest();

    Ok(())
}

#[laravel::test]
async fn cross_site_requests_without_a_csrf_token_are_rejected(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;

    app.post("/api/v1/auth/login")
        .header("sec-fetch-site", "cross-site")
        .json(json!({ "user": user.username, "password": "password" }))
        .await
        .assert_forbidden()
        .assert_guest();

    Ok(())
}

#[laravel::test]
async fn users_can_sign_out(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;

    app.post("/api/v1/auth/logout")
        .acting_as(&user)
        .await
        .assert_no_content()
        .assert_guest();

    Ok(())
}

#[laravel::test]
async fn guests_cannot_sign_out(app: Application) {
    app.post("/api/v1/auth/logout").await.assert_unauthorized();
}
