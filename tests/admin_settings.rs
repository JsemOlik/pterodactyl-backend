use app::mail::{Branded, TestEmail};
use app::models::{ActivityLog, User};
use app::settings::Settings;
use laravel::auth::ResetPasswordEmail;
use laravel::mail;
use laravel::testing::prelude::*;

fn sending_over_smtp() -> Application {
    app::testing::configure()
        .with_env("MAIL_MAILER", "smtp")
        .with_env("MAIL_HOST", "env.example.com")
        .with_env("MAIL_PORT", "2525")
        .with_env("MAIL_ENCRYPTION", "none")
        .with_env("MAIL_PASSWORD", "from-env")
        .with_env("MAIL_FROM_ADDRESS", "env@example.com")
        .with_env("MAIL_FROM_NAME", "Env Panel")
        .create()
}

fn mail_input() -> serde_json::Value {
    json!({
        "host": "smtp.example.com", "port": 587, "encryption": "starttls", "username": "panel",
        "password": "s3cret", "from_address": "noreply@example.com", "from_name": "Game Host"
    })
}

#[laravel::test]
async fn settings_start_from_the_environment(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;

    app.get("/api/v1/admin/settings")
        .acting_as(&admin)
        .await
        .assert_ok()
        .assert_json_path("general.name", json!("Pterodactyl"))
        .assert_json_path("mail.mailer", json!("log"))
        .assert_json_path("mail.editable", json!(false));
    app.put("/api/v1/admin/settings/mail")
        .acting_as(&admin)
        .json(mail_input())
        .await
        .assert_status(409);

    Ok(())
}

#[laravel::test]
async fn renaming_the_panel_shows_everywhere(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let mail = mail::fake();

    app.put("/api/v1/admin/settings/general")
        .acting_as(&admin)
        .json(json!({ "name": "  Game Host  ", "default_theme": "system" }))
        .await
        .assert_ok()
        .assert_json_path("general.name", json!("Game Host"));
    app.get("/api/v1/meta")
        .await
        .assert_json_path("name", json!("Game Host"));

    // Emails show the new name, and are from it while MAIL_FROM_NAME is unset.
    let user = User::factory().create().await?;
    app.post("/api/v1/auth/password/forgot")
        .json(json!({ "email": user.email }))
        .await
        .assert_no_content();
    let emails = mail.queued::<Branded<ResetPasswordEmail>>();
    assert!(emails[0].html().unwrap().contains("Game Host"));
    assert_eq!(emails[0].from().name(), Some("Game Host"));
    assert!(!emails[0].html().unwrap().contains("Pterodactyl"));

    // So does a new authenticator.
    let setup = app
        .post("/api/v1/account/two-factor")
        .acting_as(&user)
        .await
        .assert_ok()
        .json();
    assert!(setup["otpauth_url"].as_str().unwrap().contains("issuer=Game%20Host"));

    let events: Vec<String> = ActivityLog::query()
        .get()
        .await?
        .into_iter()
        .map(|log| log.event)
        .collect();
    assert_eq!(events, ["admin:settings.general"]);

    Ok(())
}

#[laravel::test(app = sending_over_smtp)]
async fn mail_settings_replace_the_environment_and_keep_the_password_hidden(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;

    app.get("/api/v1/admin/settings")
        .acting_as(&admin)
        .await
        .assert_json_path("mail.editable", json!(true))
        .assert_json_path("mail.host", json!("env.example.com"))
        .assert_json_path("mail.port", json!(2525))
        .assert_json_path("mail.encryption", json!("none"))
        .assert_json_path("mail.has_password", json!(true))
        .assert_json_path("mail.from_name", json!("Env Panel"));

    let saved = app
        .put("/api/v1/admin/settings/mail")
        .acting_as(&admin)
        .json(mail_input())
        .await
        .assert_ok()
        .json();
    assert_eq!(saved["mail"]["host"], "smtp.example.com");
    assert_eq!(saved["mail"]["has_password"], true);
    assert!(saved["mail"].get("password").is_none());
    let smtp = Settings::load().await?.smtp()?;
    assert_eq!(smtp.password.as_deref(), Some("s3cret"));
    let stored = app::models::Setting::first_where(app::models::Setting::key.eq("mail"))
        .await?
        .unwrap();
    assert!(
        !stored.value.0.to_string().contains("s3cret"),
        "the password is stored encrypted"
    );

    // Left out, the password stays; empty, it's removed.
    let mut input = mail_input();
    input.as_object_mut().unwrap().remove("password");
    app.put("/api/v1/admin/settings/mail")
        .acting_as(&admin)
        .json(input)
        .await
        .assert_ok();
    assert_eq!(Settings::load().await?.smtp()?.password.as_deref(), Some("s3cret"));
    let mut input = mail_input();
    input["password"] = json!("");
    app.put("/api/v1/admin/settings/mail")
        .acting_as(&admin)
        .json(input)
        .await
        .assert_json_path("mail.has_password", json!(false));

    let mut input = mail_input();
    input["encryption"] = json!("ssl3");
    input["from_address"] = json!("not-an-email");
    app.put("/api/v1/admin/settings/mail")
        .acting_as(&admin)
        .json(input)
        .await
        .assert_unprocessable();

    Ok(())
}

#[laravel::test(app = sending_over_smtp)]
async fn saving_mail_settings_without_a_password_keeps_the_one_from_the_environment(
    app: Application,
) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let mut input = mail_input();
    input.as_object_mut().unwrap().remove("password");

    app.put("/api/v1/admin/settings/mail")
        .acting_as(&admin)
        .json(input)
        .await
        .assert_json_path("mail.has_password", json!(true));
    assert_eq!(Settings::load().await?.smtp()?.password.as_deref(), Some("from-env"));

    Ok(())
}

#[laravel::test]
async fn test_emails_go_to_the_admin_from_the_configured_sender(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let mail = mail::fake();

    app.post("/api/v1/admin/settings/mail/test")
        .acting_as(&admin)
        .await
        .assert_no_content();
    let sent = mail.sent::<Branded<TestEmail>>();
    assert_eq!(sent.len(), 1);
    assert!(sent[0].has_to(&admin.email));

    Ok(())
}

#[laravel::test(app = sending_over_smtp)]
async fn a_mail_server_that_cannot_be_reached_is_reported(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let mut input = mail_input();
    input["host"] = json!("127.0.0.1");
    input["port"] = json!(9);
    input["encryption"] = json!("none");
    app.put("/api/v1/admin/settings/mail")
        .acting_as(&admin)
        .json(input)
        .await
        .assert_ok();

    app.post("/api/v1/admin/settings/mail/test")
        .acting_as(&admin)
        .await
        .assert_status(502);

    Ok(())
}

#[laravel::test]
async fn only_admins_see_or_change_settings(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;

    app.get("/api/v1/admin/settings")
        .acting_as(&user)
        .await
        .assert_forbidden();
    app.put("/api/v1/admin/settings/general")
        .acting_as(&user)
        .json(json!({ "name": "Mine", "default_theme": "dark" }))
        .await
        .assert_forbidden();

    Ok(())
}

#[laravel::test]
async fn the_default_theme_reaches_every_browser(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;

    app.get("/api/v1/meta")
        .await
        .assert_json_path("default_theme", json!("system"));
    app.put("/api/v1/admin/settings/general")
        .acting_as(&admin)
        .json(json!({ "name": "Pterodactyl", "default_theme": "classic" }))
        .await
        .assert_ok()
        .assert_json_path("general.default_theme", json!("classic"));
    // Guests see it too, so the sign-in page already has the panel's look.
    app.get("/api/v1/meta")
        .await
        .assert_json_path("default_theme", json!("classic"));

    app.put("/api/v1/admin/settings/general")
        .acting_as(&admin)
        .json(json!({ "name": "Pterodactyl", "default_theme": "neon" }))
        .await
        .assert_invalid(&["default_theme"]);

    Ok(())
}
