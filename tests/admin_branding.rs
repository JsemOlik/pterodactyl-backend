use app::mail::Branded;
use app::models::User;
use app::settings::Settings;
use laravel::auth::ResetPasswordEmail;
use laravel::http::client::Attachment;
use laravel::mail;
use laravel::storage;
use laravel::testing::prelude::*;

const SVG: &str = r#"<?xml version="1.0"?><svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 8 8"><rect width="8" height="8"/></svg>"#;

#[laravel::test]
async fn an_uploaded_logo_is_served_shown_and_replaced(app: Application) -> laravel::Result<()> {
    let disk = storage::fake("local")?;
    let admin = User::factory().admin().create().await?;

    let saved = app
        .post("/api/v1/admin/settings/logo")
        .acting_as(&admin)
        .attach("logo", Attachment::fake_image("logo.png", 64, 64))
        .await
        .assert_ok()
        .json();
    let url = saved["branding"]["logo_url"].as_str().unwrap().to_owned();
    assert!(url.ends_with(".png"), "{url}");
    let file = Settings::load().await?.branding.logo.unwrap();
    disk.assert_exists(&format!("branding/{file}")).await;

    app.get("/api/v1/meta").await.assert_json_path("logo_url", json!(url));
    app.get(format!("/api/v1/branding/{file}"))
        .await
        .assert_ok()
        .assert_header("content-type", "image/png")
        .assert_header("cache-control", "public, max-age=31536000, immutable");

    // Emails show it in their header.
    let mail = mail::fake();
    let user = User::factory().create().await?;
    app.post("/api/v1/auth/password/forgot")
        .json(json!({ "email": user.email }))
        .await
        .assert_no_content();
    assert!(
        mail.queued::<Branded<ResetPasswordEmail>>()[0]
            .html()
            .unwrap()
            .contains(&url)
    );

    // A new logo replaces the file; the old URL stops working.
    let replaced = app
        .post("/api/v1/admin/settings/logo")
        .acting_as(&admin)
        .attach("logo", Attachment::from_data(SVG, "logo.svg"))
        .await
        .assert_ok()
        .json();
    assert!(replaced["branding"]["logo_url"].as_str().unwrap().ends_with(".svg"));
    disk.assert_missing(&format!("branding/{file}")).await;
    app.get(format!("/api/v1/branding/{file}")).await.assert_not_found();
    let svg = Settings::load().await?.branding.logo.unwrap();
    app.get(format!("/api/v1/branding/{svg}"))
        .await
        .assert_ok()
        .assert_header("content-type", "image/svg+xml")
        .assert_header(
            "content-security-policy",
            "default-src 'none'; style-src 'unsafe-inline'; sandbox",
        );

    // Removing it goes back to the default mark.
    app.delete("/api/v1/admin/settings/logo")
        .acting_as(&admin)
        .await
        .assert_ok()
        .assert_json_path("branding.logo_url", json!(null));
    disk.assert_missing(&format!("branding/{svg}")).await;
    app.get("/api/v1/meta").await.assert_json_path("logo_url", json!(null));

    Ok(())
}

#[laravel::test]
async fn only_images_without_scripts_are_accepted(app: Application) -> laravel::Result<()> {
    storage::fake("local")?;
    let admin = User::factory().admin().create().await?;

    for (name, contents) in [
        ("logo.png", "not really a png".to_owned()),
        (
            "logo.svg",
            r#"<svg xmlns="http://www.w3.org/2000/svg"><script>alert(1)</script></svg>"#.to_owned(),
        ),
        (
            "logo.svg",
            r#"<svg xmlns="http://www.w3.org/2000/svg" onload="alert(1)"/>"#.to_owned(),
        ),
        ("page.html", "<html><svg></svg></html>".to_owned()),
    ] {
        app.post("/api/v1/admin/settings/logo")
            .acting_as(&admin)
            .attach("logo", Attachment::from_data(contents, name))
            .await
            .assert_unprocessable();
    }
    app.post("/api/v1/admin/settings/logo")
        .acting_as(&admin)
        .attach("logo", Attachment::fake("huge.png", 3000))
        .await
        .assert_unprocessable();
    assert!(Settings::load().await?.branding.logo.is_none());

    Ok(())
}

#[laravel::test]
async fn files_other_than_the_current_logo_are_not_served(app: Application) -> laravel::Result<()> {
    let disk = storage::fake("local")?;
    storage::put("branding/old.png", "old").await?;
    storage::put("secrets.txt", "secret").await?;
    disk.assert_exists("branding/old.png").await;

    app.get("/api/v1/branding/old.png").await.assert_not_found();
    app.get("/api/v1/branding/..%2Fsecrets.txt").await.assert_not_found();

    Ok(())
}

#[laravel::test]
async fn only_admins_change_the_logo(app: Application) -> laravel::Result<()> {
    storage::fake("local")?;
    let user = User::factory().create().await?;

    app.post("/api/v1/admin/settings/logo")
        .acting_as(&user)
        .attach("logo", Attachment::fake_image("logo.png", 8, 8))
        .await
        .assert_forbidden();
    app.delete("/api/v1/admin/settings/logo")
        .acting_as(&user)
        .await
        .assert_forbidden();

    Ok(())
}
