use app::models::{DeployKey, Node, User};
use laravel::testing::prelude::*;
use laravel::time::ToSpan;

fn wings_token(node: &Node) -> String {
    format!("{}.{}", node.daemon_token_id, node.daemon_token.as_str())
}

#[laravel::test]
async fn wings_needs_its_node_token(app: Application) -> laravel::Result<()> {
    let node = Node::factory().create().await?;

    app.get("/api/remote/servers")
        .header("accept", "application/json")
        .await
        .assert_unauthorized();
    app.get("/api/remote/servers")
        .token("no-dot-here")
        .header("accept", "application/json")
        .await
        .assert_status(400);
    app.get("/api/remote/servers")
        .token(format!("{}.wrong", node.daemon_token_id))
        .header("accept", "application/json")
        .await
        .assert_forbidden();
    app.get("/api/remote/servers")
        .token(format!("unknown.{}", node.daemon_token.as_str()))
        .header("accept", "application/json")
        .await
        .assert_forbidden();

    Ok(())
}

#[laravel::test]
async fn wings_boots_against_an_empty_node(app: Application) -> laravel::Result<()> {
    let node = Node::factory().create().await?;

    // Wings asks for page 0 first.
    app.get("/api/remote/servers?page=0&per_page=50")
        .token(wings_token(&node))
        .header("accept", "application/json")
        .await
        .assert_ok()
        .assert_exact_json(json!({
            "data": [],
            "meta": { "current_page": 1, "from": null, "last_page": 1, "per_page": 50, "to": null, "total": 0 },
        }));

    // ...and reports back with a literal `null` body once it has booted.
    app.post("/api/remote/servers/reset")
        .token(wings_token(&node))
        .header("accept", "application/json")
        .header("content-type", "application/json")
        .body("null")
        .await
        .assert_no_content();

    app.get("/api/remote/servers/0b7d6c32-8a0e-4b8c-9b8e-3f2c4f5a6b7c")
        .token(wings_token(&node))
        .header("accept", "application/json")
        .await
        .assert_not_found();

    Ok(())
}

#[laravel::test]
async fn wings_configure_fetches_its_node_with_a_deploy_key(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let node = Node::factory().create().await?;
    let other = Node::factory().create().await?;

    let created = app
        .post(format!("/api/v1/admin/nodes/{}/deploy-key", node.id))
        .acting_as(&admin)
        .await;
    created.assert_created();
    let token = created.json()["token"].as_str().unwrap().to_owned();
    let command = created.json()["command"].as_str().unwrap().to_owned();
    assert!(
        command.contains(&format!("--token {token} --node {}", node.id)),
        "{command}"
    );

    let configuration = app
        .get(format!("/api/application/nodes/{}/configuration", node.id))
        .token(&token)
        .header("accept", "application/vnd.pterodactyl.v1+json")
        .await;
    configuration
        .assert_ok()
        .assert_json_path("uuid", json!(node.uuid))
        .assert_json_path("token_id", json!(node.daemon_token_id))
        .assert_json_path("token", json!(node.daemon_token.as_str()))
        .assert_json_path("api.port", json!(node.daemon_listen));

    app.get(format!("/api/application/nodes/{}/configuration", other.id))
        .token(&token)
        .header("accept", "application/json")
        .await
        .assert_forbidden();
    app.get(format!("/api/application/nodes/{}/configuration", node.id))
        .token("ptdk_notarealkeyatallnotarealkeyatallnotareal")
        .header("accept", "application/json")
        .await
        .assert_forbidden();

    // Keys only last an hour.
    app.travel(61.minutes());
    app.get(format!("/api/application/nodes/{}/configuration", node.id))
        .token(&token)
        .header("accept", "application/json")
        .await
        .assert_forbidden();
    assert_eq!(DeployKey::query().count().await?, 1);

    Ok(())
}

#[laravel::test]
async fn only_admins_create_deploy_keys(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    let node = Node::factory().create().await?;

    app.post(format!("/api/v1/admin/nodes/{}/deploy-key", node.id))
        .acting_as(&user)
        .await
        .assert_forbidden();

    Ok(())
}
