use app::models::User;
use laravel::testing::prelude::*;

#[laravel::test]
async fn it_creates_an_admin_from_options(app: Application) -> laravel::Result<()> {
    app.command("p:user:make --email Admin@Example.com --username Admin --password secret-password --admin")
        .await
        .assert_successful();

    let user = User::first_where(User::username.eq("admin"))
        .await?
        .expect("user was created");
    assert_eq!(user.email, "admin@example.com");
    assert!(user.root_admin);
    assert_eq!(user.uuid.get_version_num(), 4, "Wings only accepts v4 UUIDs");

    Ok(())
}

#[laravel::test]
async fn it_refuses_duplicates_and_weak_passwords(app: Application) -> laravel::Result<()> {
    let existing = User::factory().create().await?;

    app.command_args([
        "p:user:make",
        "--email",
        &existing.email,
        "--username",
        "someone-else",
        "--name",
        "Someone",
        "--password",
        "short",
    ])
    .await
    .assert_failed()
    .assert_error_output_contains("already exists")
    .assert_error_output_contains("at least 8 characters");

    Ok(())
}
