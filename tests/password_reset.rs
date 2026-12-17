use app::mail::Branded;
use app::models::User;
use laravel::auth::ResetPasswordEmail;
use laravel::hash;
use laravel::mail;
use laravel::testing::prelude::*;

#[laravel::test]
async fn users_can_reset_their_password_from_the_emailed_link(app: Application) -> laravel::Result<()> {
    let mail = mail::fake();
    let user = User::factory().create().await?;

    app.post("/api/v1/auth/password/forgot")
        .json(json!({ "email": user.email.to_uppercase() }))
        .await
        .assert_no_content();

    let emails = mail.queued::<Branded<ResetPasswordEmail>>();
    assert_eq!(emails.len(), 1);
    let email = &emails[0].mailable().mail;
    assert!(emails[0].has_to(&user.email));
    assert!(
        email
            .url
            .starts_with(&format!("http://localhost:3000/password/reset/{}?email=", email.token)),
        "the link points at the SPA: {}",
        email.url
    );

    app.post("/api/v1/auth/password/reset")
        .json(json!({
            "token": email.token,
            "email": user.email,
            "password": "a-new-password",
            "password_confirmation": "a-new-password",
        }))
        .await
        .assert_no_content();

    let user = User::find_or_fail(user.id).await?;
    assert!(hash::check("a-new-password", &user.password).await);

    Ok(())
}

#[laravel::test]
async fn unknown_emails_get_the_same_response_and_no_email(app: Application) {
    let mail = mail::fake();

    app.post("/api/v1/auth/password/forgot")
        .json(json!({ "email": "nobody@example.com" }))
        .await
        .assert_no_content();

    mail.assert_queued_times::<Branded<ResetPasswordEmail>>(0)
        .assert_nothing_sent();
}

#[laravel::test]
async fn a_bad_token_is_rejected(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;

    app.post("/api/v1/auth/password/reset")
        .json(json!({
            "token": "not-a-real-token",
            "email": user.email,
            "password": "a-new-password",
            "password_confirmation": "a-new-password",
        }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["email"]);

    let user = User::find_or_fail(user.id).await?;
    assert!(hash::check("password", &user.password).await);

    Ok(())
}

#[laravel::test]
async fn the_new_password_must_be_confirmed(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;

    app.post("/api/v1/auth/password/reset")
        .json(json!({
            "token": "anything",
            "email": user.email,
            "password": "a-new-password",
            "password_confirmation": "something-else",
        }))
        .await
        .assert_unprocessable()
        .assert_invalid(&["password"]);

    Ok(())
}

#[laravel::test]
async fn reset_requests_are_throttled(app: Application) {
    let _mail = mail::fake();

    for _ in 0..3 {
        app.post("/api/v1/auth/password/forgot")
            .json(json!({ "email": "someone@example.com" }))
            .await
            .assert_no_content();
    }

    app.post("/api/v1/auth/password/forgot")
        .json(json!({ "email": "someone@example.com" }))
        .await
        .assert_too_many_requests();
}
