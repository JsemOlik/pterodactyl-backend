use std::net::IpAddr;

use app::models::{ActivityLog, User};
use laravel::testing::prelude::*;

fn behind_a_proxy() -> Application {
    app::testing::configure()
        .with_env("TRUSTED_PROXIES", "127.0.0.0/8, ::1")
        .create()
}

async fn failed_sign_in_ip(app: &Application) -> laravel::Result<IpAddr> {
    let user = User::factory().create().await?;
    app.post("/api/v1/auth/login")
        .header("x-forwarded-for", "203.0.113.9")
        .json(json!({ "user": user.username, "password": "wrong" }))
        .await
        .assert_unprocessable();

    let entry = ActivityLog::query()
        .filter(ActivityLog::event.eq("auth:fail"))
        .first_or_fail()
        .await?;
    Ok(entry.ip)
}

#[laravel::test(app = behind_a_proxy)]
async fn a_trusted_proxy_passes_on_the_clients_address(app: Application) -> laravel::Result<()> {
    assert_eq!(failed_sign_in_ip(&app).await?, "203.0.113.9".parse::<IpAddr>().unwrap());

    Ok(())
}

#[laravel::test]
async fn forwarded_addresses_are_ignored_without_trusted_proxies(app: Application) -> laravel::Result<()> {
    assert_ne!(failed_sign_in_ip(&app).await?, "203.0.113.9".parse::<IpAddr>().unwrap());

    Ok(())
}
