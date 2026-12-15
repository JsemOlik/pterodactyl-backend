use app::models::User;
use laravel::hash;
use laravel::testing::prelude::*;

#[laravel::test]
async fn users_can_change_their_email(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;

    app.put("/api/v1/account/email")
        .acting_as(&user)
        .json(json!({ "email": "New.Address@Example.com", "password": "password" }))
        .await
        .assert_ok()
        .assert_json_path("email", json!("new.address@example.com"));

    assert_eq!(User::find_or_fail(user.id).await?.email, "new.address@example.com");

    Ok(())
}

#[laravel::test]
async fn changing_email_needs_the_password_and_a_free_address(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    let other = User::factory().create().await?;

    app.put("/api/v1/account/email")
        .acting_as(&user)
        .json(json!({ "email": "fresh@example.com", "password": "wrong-password" }))
        .await
        .assert_invalid(&["password"]);

    app.put("/api/v1/account/email")
        .acting_as(&user)
        .json(json!({ "email": other.email, "password": "password" }))
        .await
        .assert_invalid(&["email"]);

    app.put("/api/v1/account/email")
        .acting_as(&user)
        .json(json!({ "email": user.email, "password": "password" }))
        .await
        .assert_ok();

    Ok(())
}

#[laravel::test]
async fn users_can_change_their_password(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;

    app.put("/api/v1/account/password")
        .acting_as(&user)
        .json(json!({
            "current_password": "password",
            "password": "a-new-password",
            "password_confirmation": "a-new-password",
        }))
        .await
        .assert_no_content();

    assert!(hash::check("a-new-password", &User::find_or_fail(user.id).await?.password).await);

    Ok(())
}

#[laravel::test]
async fn changing_password_needs_the_current_one_and_a_confirmation(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;

    app.put("/api/v1/account/password")
        .acting_as(&user)
        .json(json!({
            "current_password": "wrong-password",
            "password": "a-new-password",
            "password_confirmation": "a-new-password",
        }))
        .await
        .assert_invalid(&["current_password"]);

    app.put("/api/v1/account/password")
        .acting_as(&user)
        .json(json!({
            "current_password": "password",
            "password": "a-new-password",
            "password_confirmation": "something-else",
        }))
        .await
        .assert_invalid(&["password"]);

    assert!(hash::check("password", &User::find_or_fail(user.id).await?.password).await);

    Ok(())
}
