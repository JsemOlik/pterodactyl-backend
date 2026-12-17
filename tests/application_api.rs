use app::models::{Access, ApiKey, KeyKind, Node, Scopes, User};
use laravel::db::Json;
use laravel::model::{create, update};
use laravel::testing::prelude::*;

/// An application key for `user` with these scopes, as the bearer token to send.
async fn application_key(user: &User, scopes: Scopes) -> laravel::Result<String> {
    let token = ApiKey::generate(KeyKind::Application);
    create!(ApiKey {
        user_id: user.id,
        kind: KeyKind::Application,
        identifier: token.identifier,
        token_hash: token.token_hash,
        description: "Billing",
        allowed_ips: Json(Vec::<String>::new()),
        scopes: Json(scopes),
    })
    .await?;

    Ok(token.token)
}

async fn admin() -> laravel::Result<User> {
    User::factory().admin().create().await
}

#[laravel::test]
async fn users_render_in_the_old_panels_envelope(app: Application) -> laravel::Result<()> {
    let admin = admin().await?;
    let token = application_key(&admin, Scopes::full()).await?;
    let mut owner = User::factory().create().await?;
    update!(owner {
        name: "Olive Owner",
        external_id: Some("ext-owner".to_owned())
    })
    .await?;

    let response = app
        .get(format!("/api/application/users/{}", owner.id))
        .token(&token)
        .await;
    response
        .assert_ok()
        .assert_json_path("object", json!("user"))
        .assert_json_path("attributes.id", json!(owner.id))
        .assert_json_path("attributes.external_id", json!("ext-owner"))
        .assert_json_path("attributes.first_name", json!("Olive"))
        .assert_json_path("attributes.last_name", json!("Owner"))
        .assert_json_path("attributes.2fa", json!(false))
        .assert_json_path("attributes.relationships", json!([]))
        .assert_json_path("attributes.extensions", json!({}));
    let created_at = response.json()["attributes"]["created_at"].as_str().unwrap().to_owned();
    assert!(created_at.ends_with("+00:00"), "{created_at}");

    app.get("/api/application/users/external/ext-owner")
        .token(&token)
        .await
        .assert_ok()
        .assert_json_path("attributes.id", json!(owner.id));

    app.get("/api/application/users?per_page=1&page=2")
        .token(&token)
        .await
        .assert_ok()
        .assert_json_path("object", json!("list"))
        .assert_json_path("data.0.object", json!("user"))
        .assert_json_path("meta.pagination.total", json!(2))
        .assert_json_path("meta.pagination.count", json!(1))
        .assert_json_path("meta.pagination.per_page", json!(1))
        .assert_json_path("meta.pagination.current_page", json!(2))
        .assert_json_path("meta.pagination.total_pages", json!(2));

    Ok(())
}

#[laravel::test]
async fn errors_use_the_old_panels_shape(app: Application) -> laravel::Result<()> {
    let admin = admin().await?;
    let token = application_key(&admin, Scopes::full()).await?;

    app.get("/api/application/users/999999")
        .token(&token)
        .await
        .assert_not_found()
        .assert_exact_json(json!({ "errors": [{
            "code": "NotFoundHttpException",
            "status": "404",
            "detail": "The requested resource could not be found on the server.",
        }]}));

    app.get("/api/application/users?per_page=101")
        .token(&token)
        .await
        .assert_unprocessable()
        .assert_json_path("errors.0.code", json!("ValidationException"))
        .assert_json_path("errors.0.meta.source_field", json!("per_page"));

    app.get("/api/application/users")
        .await
        .assert_unauthorized()
        .assert_json_path("errors.0.code", json!("AuthenticationException"));

    let reader = application_key(
        &admin,
        Scopes {
            locations: Access::Read,
            ..Scopes::default()
        },
    )
    .await?;
    app.get("/api/application/users")
        .token(&reader)
        .await
        .assert_forbidden()
        .assert_json_path("errors.0.code", json!("AccessDeniedHttpException"))
        .assert_json_path("errors.0.detail", json!("This action is unauthorized."));

    Ok(())
}

#[laravel::test]
async fn only_root_admins_reach_the_application_api(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    let token = application_key(&user, Scopes::full()).await?;

    app.get("/api/application/users")
        .token(&token)
        .await
        .assert_forbidden()
        .assert_json_path(
            "errors.0.detail",
            json!("This account does not have permission to access the API."),
        );

    // Application keys don't act as their owner on the account API.
    app.get("/api/v1/account").token(&token).await.assert_unauthorized();

    Ok(())
}

#[laravel::test]
async fn includes_follow_the_keys_scopes(app: Application) -> laravel::Result<()> {
    let admin = admin().await?;
    let full = application_key(&admin, Scopes::full()).await?;
    let users_only = application_key(
        &admin,
        Scopes {
            users: Access::Read,
            ..Scopes::default()
        },
    )
    .await?;

    app.get(format!("/api/application/users/{}?include=servers", admin.id))
        .token(&full)
        .await
        .assert_ok()
        .assert_json_path(
            "attributes.relationships.servers",
            json!({ "object": "list", "data": [] }),
        );

    app.get(format!(
        "/api/application/users/{}?include=servers,does-not-exist",
        admin.id
    ))
    .token(&users_only)
    .await
    .assert_ok()
    .assert_json_path(
        "attributes.relationships",
        json!({ "servers": { "object": "null_resource", "attributes": null } }),
    );

    Ok(())
}

#[laravel::test]
async fn an_application_key_that_reads_nodes_fetches_their_configuration(app: Application) -> laravel::Result<()> {
    let admin = admin().await?;
    let node = Node::factory().create().await?;
    let reader = application_key(
        &admin,
        Scopes {
            nodes: Access::Read,
            ..Scopes::default()
        },
    )
    .await?;
    let blind = application_key(
        &admin,
        Scopes {
            servers: Access::Write,
            ..Scopes::default()
        },
    )
    .await?;

    app.get(format!("/api/application/nodes/{}/configuration", node.id))
        .token(&reader)
        .await
        .assert_ok()
        .assert_json_path("uuid", json!(node.uuid));
    app.get(format!("/api/application/nodes/{}/configuration", node.id))
        .token(&blind)
        .await
        .assert_forbidden();
    app.get(format!("/api/application/nodes/{}/configuration", node.id))
        .await
        .assert_unauthorized();

    Ok(())
}
