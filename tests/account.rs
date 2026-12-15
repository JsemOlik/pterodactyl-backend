use app::models::User;
use laravel::testing::prelude::*;

#[laravel::test]
async fn the_signed_in_user_can_see_their_account(app: Application) -> laravel::Result<()> {
    let user = User::factory().admin().create().await?;

    let response = app.get("/api/v1/account").acting_as(&user).await;

    response
        .assert_ok()
        .assert_json_path("email", json!(user.email))
        .assert_json_path("root_admin", json!(true));
    assert!(
        response.json()["password"].is_null(),
        "the password hash must never be serialized"
    );

    Ok(())
}

#[laravel::test]
async fn guests_get_a_401(app: Application) {
    app.get("/api/v1/account").await.assert_unauthorized();
}
