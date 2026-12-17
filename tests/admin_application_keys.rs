use app::models::{ActivityLog, ApiKey, KeyKind, User};
use laravel::testing::prelude::*;

#[laravel::test]
async fn admins_create_application_keys_that_work_with_their_scopes(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;

    let created = app
        .post("/api/v1/admin/application-keys")
        .acting_as(&admin)
        .json(json!({
            "description": "Billing panel",
            "allowed_ips": ["127.0.0.1"],
            "scopes": { "servers": "write", "users": "read" }
        }))
        .await
        .assert_created()
        .json();
    let token = created["token"].as_str().unwrap().to_owned();
    assert!(token.starts_with("ptla_"));
    assert_eq!(created["key"]["scopes"]["servers"], "write");
    assert_eq!(created["key"]["scopes"]["nodes"], "none");
    assert_eq!(created["key"]["owner"]["username"], admin.username.as_str());

    app.get("/api/application/users").token(&token).await.assert_ok();
    app.get("/api/application/nodes").token(&token).await.assert_forbidden();

    let listed = app
        .get("/api/v1/admin/application-keys")
        .acting_as(&admin)
        .await
        .assert_ok()
        .json();
    assert_eq!(listed.as_array().unwrap().len(), 1);
    assert_eq!(listed[0]["identifier"], created["key"]["identifier"]);
    assert!(listed[0].get("token").is_none());

    let identifier = created["key"]["identifier"].as_str().unwrap();
    app.delete(format!("/api/v1/admin/application-keys/{identifier}"))
        .acting_as(&admin)
        .await
        .assert_no_content();
    app.get("/api/application/users")
        .token(&token)
        .await
        .assert_unauthorized();

    let events: Vec<String> = ActivityLog::query()
        .order_by(ActivityLog::id)
        .get()
        .await?
        .into_iter()
        .map(|log| log.event)
        .collect();
    assert_eq!(events, ["admin:application-key.create", "admin:application-key.delete"]);

    Ok(())
}

#[laravel::test]
async fn account_keys_are_not_listed_or_deleted_here(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let account = app
        .post("/api/v1/account/api-keys")
        .acting_as(&admin)
        .json(json!({ "description": "Mine" }))
        .await
        .assert_created()
        .json();

    app.get("/api/v1/admin/application-keys")
        .acting_as(&admin)
        .await
        .assert_json(json!([]));
    let identifier = account["key"]["identifier"].as_str().unwrap();
    app.delete(format!("/api/v1/admin/application-keys/{identifier}"))
        .acting_as(&admin)
        .await
        .assert_not_found();
    assert_eq!(
        ApiKey::query()
            .filter(ApiKey::kind.eq(KeyKind::Account))
            .count()
            .await?,
        1
    );

    Ok(())
}

#[laravel::test]
async fn bad_input_and_non_admins_are_refused(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let user = User::factory().create().await?;

    app.post("/api/v1/admin/application-keys")
        .acting_as(&admin)
        .json(json!({ "description": "Bad", "allowed_ips": ["nope"], "scopes": {} }))
        .await
        .assert_unprocessable();
    app.post("/api/v1/admin/application-keys")
        .acting_as(&admin)
        .json(json!({ "description": "Bad", "scopes": { "servers": "everything" } }))
        .await
        .assert_unprocessable();
    app.get("/api/v1/admin/application-keys")
        .acting_as(&user)
        .await
        .assert_forbidden();

    Ok(())
}
