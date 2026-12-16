use app::models::User;
use laravel::model::create;
use laravel::testing::prelude::*;

#[laravel::test]
async fn admins_search_users(app: Application) -> laravel::Result<()> {
    let admin = create!(User::factory().admin() { username: "admin" }).await?;
    create!(User::factory() { username: "steve", email: "steve@example.com", name: "Steve Builder" }).await?;
    create!(User::factory() { username: "alex", email: "alex@example.com" }).await?;

    app.get("/api/v1/admin/users")
        .acting_as(&admin)
        .await
        .assert_ok()
        .assert_json_path("total", json!(3));
    for search in ["stev", "steve@", "builder"] {
        app.get(format!("/api/v1/admin/users?search={search}"))
            .acting_as(&admin)
            .await
            .assert_json_path("total", json!(1))
            .assert_json_path("data.0.username", json!("steve"));
    }

    Ok(())
}

#[laravel::test]
async fn only_admins_list_users(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;

    app.get("/api/v1/admin/users").acting_as(&user).await.assert_forbidden();

    Ok(())
}
