//! Changes through `/api/application` beyond what `application_fixtures.rs` replays from the old panel.

use app::mail::{AccountCreated, Branded};
use app::models::{Access, Allocation, ApiKey, KeyKind, Location, Node, Scopes, Server, User};
use laravel::db::Json;
use laravel::http::client;
use laravel::mail;
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use serde_json::Value;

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

async fn full_key() -> laravel::Result<String> {
    let admin = User::factory().admin().create().await?;
    application_key(&admin, Scopes::full()).await
}

#[laravel::test]
async fn a_key_that_may_only_read_is_refused_before_its_input_is_checked(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let reader = application_key(
        &admin,
        Scopes {
            locations: Access::Read,
            ..Scopes::full()
        },
    )
    .await?;

    let response = app
        .post("/api/application/locations")
        .token(&reader)
        .json(json!({}))
        .await;
    response.assert_forbidden();
    response.assert_json_path("errors.0.code", json!("AccessDeniedHttpException"));

    let response = app
        .post("/api/application/locations")
        .token(&full_key().await?)
        .json(json!({}))
        .await;
    response
        .assert_unprocessable()
        .assert_json_path("errors.0.code", json!("ValidationException"))
        .assert_json_path("errors.0.meta.source_field", json!("short"));

    Ok(())
}

#[laravel::test]
async fn a_user_made_without_a_password_is_emailed_a_link_to_choose_one(app: Application) -> laravel::Result<()> {
    let mail = mail::fake();
    let token = full_key().await?;

    app.post("/api/application/users")
        .token(&token)
        .json(json!({
            "username": "Billing.Customer", "email": "Customer@Example.com", "first_name": "Bea", "last_name": "Buyer"
        }))
        .await
        .assert_created()
        .assert_json_path("attributes.username", json!("billing.customer"))
        .assert_json_path("attributes.email", json!("customer@example.com"))
        .assert_json_path("attributes.first_name", json!("Bea"))
        .assert_json_path("attributes.root_admin", json!(false));

    mail.assert_queued_where::<Branded<AccountCreated>>(|queued| {
        queued.has_to("customer@example.com")
            && queued.mailable().mail.choose_password
            && queued.mailable().mail.url.contains("/password/reset/")
    });

    Ok(())
}

#[laravel::test]
async fn a_user_made_with_a_password_signs_in_with_it(app: Application) -> laravel::Result<()> {
    let mail = mail::fake();
    let token = full_key().await?;

    app.post("/api/application/users")
        .token(&token)
        .json(json!({
            "username": "buyer", "email": "buyer@example.com", "first_name": "Bea", "last_name": "Buyer",
            "password": "correct horse battery"
        }))
        .await
        .assert_created();

    mail.assert_queued_where::<Branded<AccountCreated>>(|queued| !queued.mailable().mail.choose_password);
    app.post("/api/v1/auth/login")
        .json(json!({ "user": "buyer", "password": "correct horse battery" }))
        .await
        .assert_ok();

    Ok(())
}

#[laravel::test]
async fn only_a_key_that_may_change_everything_manages_root_admins(app: Application) -> laravel::Result<()> {
    let _mail = mail::fake();
    let owner = User::factory().admin().create().await?;
    let users_only = application_key(
        &owner,
        Scopes {
            users: Access::Write,
            ..Scopes::default()
        },
    )
    .await?;
    let other_admin = User::factory().admin().create().await?;
    let body = json!({
        "username": "boss", "email": "boss@example.com", "first_name": "Big", "last_name": "Boss", "root_admin": true
    });

    app.post("/api/application/users")
        .token(&users_only)
        .json(body.clone())
        .await
        .assert_forbidden();
    app.patch(format!("/api/application/users/{}", other_admin.id))
        .token(&users_only)
        .json(json!({ "first_name": "Renamed" }))
        .await
        .assert_forbidden();
    app.delete(format!("/api/application/users/{}", other_admin.id))
        .token(&users_only)
        .await
        .assert_forbidden();

    app.post("/api/application/users")
        .token(&application_key(&owner, Scopes::full()).await?)
        .json(body)
        .await
        .assert_created()
        .assert_json_path("attributes.root_admin", json!(true));

    Ok(())
}

#[laravel::test]
async fn updating_a_user_changes_only_what_is_sent(app: Application) -> laravel::Result<()> {
    let token = full_key().await?;
    let mut user = User::factory().create().await?;
    update!(user {
        name: "Olive Owner",
        external_id: Some("billing-1".to_owned()),
    })
    .await?;

    app.patch(format!("/api/application/users/{}", user.id))
        .token(&token)
        .json(json!({ "last_name": "Oyl", "password": "" }))
        .await
        .assert_ok()
        .assert_json_path("attributes.first_name", json!("Olive"))
        .assert_json_path("attributes.last_name", json!("Oyl"))
        .assert_json_path("attributes.external_id", json!("billing-1"))
        .assert_json_path("attributes.email", json!(user.email));

    app.patch(format!("/api/application/users/{}", user.id))
        .token(&token)
        .json(json!({ "external_id": "" }))
        .await
        .assert_ok()
        .assert_json_path("attributes.external_id", Value::Null);

    let taken = User::factory().create().await?;
    app.patch(format!("/api/application/users/{}", user.id))
        .token(&token)
        .json(json!({ "email": taken.email }))
        .await
        .assert_unprocessable()
        .assert_json_path("errors.0.meta.source_field", json!("email"));

    Ok(())
}

#[laravel::test]
async fn a_user_with_servers_is_not_deleted(app: Application) -> laravel::Result<()> {
    let token = full_key().await?;
    let server = Server::factory().create().await?;
    let idle = User::factory().create().await?;

    let response = app
        .delete(format!("/api/application/users/{}", server.owner_id))
        .token(&token)
        .await;
    response.assert_status(400);
    response.assert_json_path("errors.0.code", json!("DisplayException"));

    app.delete(format!("/api/application/users/{}", idle.id))
        .token(&token)
        .await
        .assert_no_content();
    assert!(User::find(idle.id).await?.is_none());

    Ok(())
}

#[laravel::test]
async fn locations_and_nodes_in_use_are_not_deleted(app: Application) -> laravel::Result<()> {
    let token = full_key().await?;
    let server = Server::factory().create().await?;
    let node = Node::find_or_fail(server.node_id).await?;

    let response = app
        .delete(format!("/api/application/locations/{}", node.location_id))
        .token(&token)
        .await;
    response.assert_status(400);
    response.assert_json_path("errors.0.code", json!("HasActiveNodesException"));

    let response = app
        .delete(format!("/api/application/nodes/{}", node.id))
        .token(&token)
        .await;
    response.assert_status(400);
    response.assert_json_path("errors.0.code", json!("HasActiveServersException"));

    let empty = Location::factory().create().await?;
    app.delete(format!("/api/application/locations/{}", empty.id))
        .token(&token)
        .await
        .assert_no_content();

    Ok(())
}

fn node_body(location: &Location) -> Value {
    json!({
        "name": "node-gamma", "location_id": location.id, "fqdn": "wings.example.com", "scheme": "https",
        "memory": 2048, "memory_overallocate": 0, "disk": 20480, "disk_overallocate": 0,
        "daemon_listen": 8080, "daemon_sftp": 2022
    })
}

#[laravel::test]
async fn a_node_made_with_only_the_required_fields_gets_the_defaults(app: Application) -> laravel::Result<()> {
    let token = full_key().await?;
    let location = Location::factory().create().await?;

    app.post("/api/application/nodes")
        .token(&token)
        .json(node_body(&location))
        .await
        .assert_created()
        .assert_json_path("attributes.public", json!(true))
        .assert_json_path("attributes.upload_size", json!(100))
        .assert_json_path("attributes.daemon_base", json!("/var/lib/pterodactyl/volumes"));

    Ok(())
}

#[laravel::test]
async fn a_node_change_wings_does_not_take_is_saved_but_reported(app: Application) -> laravel::Result<()> {
    let token = full_key().await?;
    let node = Node::factory().create().await?;
    let location = Location::find_or_fail(node.location_id).await?;
    let _wings = client::fake().with("*", client::failed_connection());

    let body = json!({ "name": "renamed", "reset_secret": true });
    let response = app
        .patch(format!("/api/application/nodes/{}", node.id))
        .token(&token)
        .json(merged(node_body(&location), body))
        .await;
    response.assert_status(400);
    response.assert_json_path("errors.0.code", json!("ConfigurationNotPersistedException"));

    let saved = Node::find_or_fail(node.id).await?;
    assert_eq!(saved.name, "renamed");
    assert_ne!(saved.daemon_token_id, node.daemon_token_id);

    Ok(())
}

fn merged(mut body: Value, extra: Value) -> Value {
    body.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    body
}

#[laravel::test]
async fn allocations_are_added_and_only_free_ones_deleted(app: Application) -> laravel::Result<()> {
    let token = full_key().await?;
    let node = Node::factory().create().await?;
    let other = Node::factory().create().await?;

    app.post(format!("/api/application/nodes/{}/allocations", node.id))
        .token(&token)
        .json(json!({ "ip": "10.0.0.5", "alias": "play.example.com", "ports": ["25565", "25570-25572"] }))
        .await
        .assert_no_content();
    let allocations = Allocation::query()
        .filter(Allocation::node_id.eq(node.id))
        .get()
        .await?;
    assert_eq!(allocations.len(), 4);

    // The old panel took ports as numbers too.
    app.post(format!("/api/application/nodes/{}/allocations", other.id))
        .token(&token)
        .json(json!({ "ip": "10.0.0.6", "ports": [25565, "25566"] }))
        .await
        .assert_no_content();
    assert_eq!(
        Allocation::query()
            .filter(Allocation::node_id.eq(other.id))
            .count()
            .await?,
        2
    );
    assert!(
        allocations
            .iter()
            .all(|allocation| allocation.ip_alias.as_deref() == Some("play.example.com"))
    );

    let response = app
        .post(format!("/api/application/nodes/{}/allocations", node.id))
        .token(&token)
        .json(json!({ "ip": "10.0.0.5", "ports": ["80"] }))
        .await;
    response
        .assert_unprocessable()
        .assert_json_path("errors.0.meta.source_field", json!("ports"));

    let server = Server::factory().create().await?;
    let mut used = allocations[0].clone();
    update!(used {
        server_id: Some(server.id)
    })
    .await?;
    let response = app
        .delete(format!("/api/application/nodes/{}/allocations/{}", node.id, used.id))
        .token(&token)
        .await;
    response.assert_status(400);
    response.assert_json_path("errors.0.code", json!("ServerUsingAllocationException"));

    let free = &allocations[1];
    app.delete(format!("/api/application/nodes/{}/allocations/{}", other.id, free.id))
        .token(&token)
        .await
        .assert_not_found();
    app.delete(format!("/api/application/nodes/{}/allocations/{}", node.id, free.id))
        .token(&token)
        .await
        .assert_no_content();
    assert!(Allocation::find(free.id).await?.is_none());

    Ok(())
}
