//! Server changes through `/api/application` beyond what `application_fixtures.rs` replays from the old panel.

use app::models::{
    Access, Allocation, ApiKey, Egg, EggVariable, KeyKind, Node, Scopes, Server, ServerStatus, ServerTransfer,
    ServerVariable, Tag, User,
};
use laravel::db::Json;
use laravel::http::client;
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use serde_json::Value;

async fn application_key(scopes: Scopes) -> laravel::Result<String> {
    let admin = User::factory().admin().create().await?;
    let token = ApiKey::generate(KeyKind::Application);
    create!(ApiKey {
        user_id: admin.id,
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

struct Setup {
    token: String,
    owner: User,
    node: Node,
    egg: Egg,
}

async fn setup() -> laravel::Result<Setup> {
    let node = create!(Node::factory() { public: true, memory: 4096u64, disk: 20480u64 }).await?;
    let egg = Egg::factory().create().await?;
    create!(EggVariable::factory() {
        egg: &egg,
        name: "Server Jar File",
        env_variable: "SERVER_JARFILE",
        default_value: "server.jar",
        rules: r"required|regex:/^([\w\d._-]+)(\.jar)$/",
    })
    .await?;

    Ok(Setup {
        token: application_key(Scopes::full()).await?,
        owner: User::factory().create().await?,
        node,
        egg,
    })
}

fn body(setup: &Setup) -> Value {
    json!({
        "name": "Billing Server", "user": setup.owner.id, "egg": setup.egg.id,
        "docker_image": "ghcr.io/pterodactyl/yolks:java_21", "startup": "java -jar {{SERVER_JARFILE}}",
        "environment": {},
        "limits": { "memory": 1024, "swap": 0, "disk": 5120, "io": 500, "cpu": 0 },
        "feature_limits": { "databases": 0, "allocations": 1, "backups": 0 }
    })
}

fn merged(mut body: Value, extra: Value) -> Value {
    body.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    body
}

/// A server on `primary`, which it takes, as servers made by the panel do.
async fn server_on(node: &Node, primary: &Allocation, egg: Option<&Egg>) -> laravel::Result<Server> {
    let server = match egg {
        Some(egg) => create!(Server::factory() { node: node, allocation: primary, egg: egg }).await?,
        None => create!(Server::factory() { node: node, allocation: primary }).await?,
    };
    let mut primary = primary.clone();
    update!(primary {
        server_id: Some(server.id)
    })
    .await?;

    Ok(server)
}

async fn allocation(node: &Node, ip: &str, port: i32) -> laravel::Result<Allocation> {
    create!(Allocation::factory() {
        node: node,
        ip: ip.parse::<std::net::IpAddr>().unwrap(),
        port,
    })
    .await
}

#[laravel::test]
async fn deployment_picks_a_free_port_in_range_on_an_unused_address(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let _wings = client::fake().with("*", 202);
    let shared = allocation(&setup.node, "10.0.0.1", 25570).await?;
    let used = allocation(&setup.node, "10.0.0.1", 25571).await?;
    server_on(&setup.node, &used, None).await?;
    allocation(&setup.node, "10.0.0.2", 25000).await?;
    let wanted = allocation(&setup.node, "10.0.0.2", 25575).await?;

    let deploy = json!({ "deploy": { "locations": [setup.node.location_id], "dedicated_ip": true, "port_range": ["25570-25580"] } });
    app.post("/api/application/servers")
        .token(&setup.token)
        .json(merged(body(&setup), deploy))
        .await
        .assert_created()
        .assert_json_path("attributes.allocation", json!(wanted.id))
        .assert_json_path("attributes.container.installed", json!(0));
    assert!(Allocation::find_or_fail(shared.id).await?.server_id.is_none());

    // Nothing else fits.
    let deploy = json!({ "deploy": { "locations": [], "dedicated_ip": true, "port_range": ["25570-25580"] } });
    app.post("/api/application/servers")
        .token(&setup.token)
        .json(merged(body(&setup), deploy))
        .await
        .assert_status(400)
        .assert_json_path("errors.0.code", json!("NoViableAllocationException"));

    // Nodes aren't reserved for deployment tags, so a tag leaves none; a tag that doesn't exist is refused.
    let tag = create!(Tag {
        name: "Modded",
        slug: "modded",
        color: "#123456"
    })
    .await?;
    let deploy = json!({ "deploy": { "locations": [], "dedicated_ip": false, "tags": [tag.slug] } });
    app.post("/api/application/servers")
        .token(&setup.token)
        .json(merged(body(&setup), deploy))
        .await
        .assert_status(400)
        .assert_json_path("errors.0.code", json!("NoViableNodeException"));
    let deploy = json!({ "deploy": { "locations": [], "dedicated_ip": false, "tags": ["missing"] } });
    app.post("/api/application/servers")
        .token(&setup.token)
        .json(merged(body(&setup), deploy))
        .await
        .assert_unprocessable()
        .assert_json_path("errors.0.meta.source_field", json!("deploy.tags"));

    Ok(())
}

#[laravel::test]
async fn a_server_needs_a_free_allocation_or_a_deployment(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let _wings = client::fake().with("*", 202);

    app.post("/api/application/servers")
        .token(&setup.token)
        .json(body(&setup))
        .await
        .assert_unprocessable()
        .assert_json_path("errors.0.meta.source_field", json!("allocation.default"));

    let used = allocation(&setup.node, "10.0.0.1", 25565).await?;
    server_on(&setup.node, &used, None).await?;
    app.post("/api/application/servers")
        .token(&setup.token)
        .json(merged(body(&setup), json!({ "allocation": { "default": used.id } })))
        .await
        .assert_unprocessable()
        .assert_json_path("errors.0.detail", json!("The selected allocation.default is invalid."));

    Ok(())
}

#[laravel::test]
async fn a_server_wings_cannot_install_is_not_kept(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let _wings = client::fake().with("*", client::failed_connection());
    let free = allocation(&setup.node, "10.0.0.1", 25565).await?;

    app.post("/api/application/servers")
        .token(&setup.token)
        .json(merged(body(&setup), json!({ "allocation": { "default": free.id } })))
        .await
        .assert_status(504)
        .assert_json_path("errors.0.code", json!("DaemonConnectionException"));
    assert_eq!(Server::query().count().await?, 0);
    assert!(Allocation::find_or_fail(free.id).await?.server_id.is_none());

    Ok(())
}

#[laravel::test]
async fn build_changes_take_legacy_limits_and_keep_a_primary_allocation(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let _wings = client::fake().with("*", 204);
    let primary = allocation(&setup.node, "10.0.0.1", 25565).await?;
    let server = server_on(&setup.node, &primary, Some(&setup.egg)).await?;
    let spare = allocation(&setup.node, "10.0.0.1", 25566).await?;
    let url = format!("/api/application/servers/{}/build", server.id);
    let features = json!({ "databases": 1, "allocations": 2, "backups": 3 });

    // The limits may be at the top level, as very old clients sent them.
    app.patch(&url)
        .token(&setup.token)
        .json(json!({ "memory": 2048, "swap": -1, "io": 500, "cpu": 50, "disk": 4096, "feature_limits": features }))
        .await
        .assert_ok()
        .assert_json_path("attributes.limits.memory", json!(2048))
        .assert_json_path("attributes.limits.swap", json!(-1));
    app.patch(&url)
        .token(&setup.token)
        .json(json!({ "limits": { "memory": 2048 }, "feature_limits": features }))
        .await
        .assert_unprocessable()
        .assert_json_path("errors.0.meta.source_field", json!("limits.swap"));

    let limits = json!({ "memory": 2048, "swap": 0, "io": 500, "cpu": 0, "disk": 4096 });
    app.patch(&url)
        .token(&setup.token)
        .json(json!({ "limits": limits, "feature_limits": features, "remove_allocations": [primary.id] }))
        .await
        .assert_status(400)
        .assert_json_path("errors.0.code", json!("DisplayException"));

    // Removing the primary one moves it to the first one added.
    app.patch(&url)
        .token(&setup.token)
        .json(json!({
            "limits": limits, "feature_limits": features,
            "add_allocations": [spare.id], "remove_allocations": [primary.id]
        }))
        .await
        .assert_ok()
        .assert_json_path("attributes.allocation", json!(spare.id));
    assert!(Allocation::find_or_fail(primary.id).await?.server_id.is_none());

    Ok(())
}

#[laravel::test]
async fn a_new_egg_keeps_the_variables_it_shares(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let _wings = client::fake().with("*", 204);
    let primary = allocation(&setup.node, "10.0.0.1", 25565).await?;
    let server = server_on(&setup.node, &primary, Some(&setup.egg)).await?;
    let jar = EggVariable::first_where(EggVariable::egg_id.eq(setup.egg.id))
        .await?
        .unwrap();
    create!(ServerVariable {
        server_id: server.id,
        variable_id: jar.id,
        value: "paper.jar",
    })
    .await?;
    let other = Egg::factory().create().await?;
    create!(EggVariable::factory() {
        egg: &other,
        env_variable: "SERVER_JARFILE",
        default_value: "default.jar",
        rules: "required|string",
    })
    .await?;

    app.patch(format!("/api/application/servers/{}/startup", server.id))
        .token(&setup.token)
        .json(json!({ "egg": other.id }))
        .await
        .assert_ok()
        .assert_json_path("attributes.egg", json!(other.id))
        .assert_json_path("attributes.container.environment.SERVER_JARFILE", json!("paper.jar"))
        .assert_json_path("attributes.container.skip_scripts", json!(false));

    Ok(())
}

#[laravel::test]
async fn suspension_waits_for_transfers_and_wings(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let primary = allocation(&setup.node, "10.0.0.1", 25565).await?;
    let server = server_on(&setup.node, &primary, Some(&setup.egg)).await?;
    let url = format!("/api/application/servers/{}", server.id);

    {
        let _wings = client::fake().with("*", client::failed_connection());
        app.post(format!("{url}/suspend"))
            .token(&setup.token)
            .await
            .assert_status(504);
        assert!(!Server::find_or_fail(server.id).await?.is_suspended());
    }

    let _wings = client::fake().with("*", 204);
    app.post(format!("{url}/suspend"))
        .token(&setup.token)
        .await
        .assert_no_content();
    assert!(Server::find_or_fail(server.id).await?.is_suspended());
    // Again is fine.
    app.post(format!("{url}/suspend"))
        .token(&setup.token)
        .await
        .assert_no_content();

    let target = create!(Node::factory() { location_id: setup.node.location_id }).await?;
    let new_allocation = allocation(&target, "10.0.0.9", 25565).await?;
    create!(ServerTransfer {
        server_id: server.id,
        old_node_id: setup.node.id,
        new_node_id: target.id,
        old_allocation_id: primary.id,
        new_allocation_id: new_allocation.id,
    })
    .await?;
    app.post(format!("{url}/unsuspend"))
        .token(&setup.token)
        .await
        .assert_status(409)
        .assert_json_path("errors.0.code", json!("ConflictHttpException"));

    Ok(())
}

#[laravel::test]
async fn reinstalling_needs_the_install_script(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let _wings = client::fake().with("*", 202);
    let primary = allocation(&setup.node, "10.0.0.1", 25565).await?;
    let mut server = server_on(&setup.node, &primary, Some(&setup.egg)).await?;
    let url = format!("/api/application/servers/{}/reinstall", server.id);

    update!(server { skip_scripts: true }).await?;
    app.post(&url)
        .token(&setup.token)
        .await
        .assert_status(400)
        .assert_json_path("errors.0.code", json!("DisplayException"));

    update!(server { skip_scripts: false }).await?;
    app.post(&url).token(&setup.token).await.assert_no_content();
    assert_eq!(
        Server::find_or_fail(server.id).await?.status,
        Some(ServerStatus::Installing)
    );

    Ok(())
}

#[laravel::test]
async fn deleting_a_server_wings_cannot_reach_needs_force(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let primary = allocation(&setup.node, "10.0.0.1", 25565).await?;
    let server = server_on(&setup.node, &primary, Some(&setup.egg)).await?;
    let _wings = client::fake().with("*", client::failed_connection());

    app.delete(format!("/api/application/servers/{}", server.id))
        .token(&setup.token)
        .await
        .assert_status(504);
    assert!(Server::find(server.id).await?.is_some());

    app.delete(format!("/api/application/servers/{}/force", server.id))
        .token(&setup.token)
        .await
        .assert_no_content();
    assert!(Server::find(server.id).await?.is_none());

    Ok(())
}

#[laravel::test]
async fn a_key_without_server_writes_is_refused(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let reader = application_key(Scopes {
        servers: Access::Read,
        ..Scopes::full()
    })
    .await?;

    app.post("/api/application/servers")
        .token(&reader)
        .json(json!({}))
        .await
        .assert_forbidden();
    let primary = allocation(&setup.node, "10.0.0.1", 25565).await?;
    let server = server_on(&setup.node, &primary, Some(&setup.egg)).await?;
    for path in ["suspend", "unsuspend", "reinstall"] {
        app.post(format!("/api/application/servers/{}/{path}", server.id))
            .token(&reader)
            .await
            .assert_forbidden();
    }
    app.delete(format!("/api/application/servers/{}", server.id))
        .token(&reader)
        .await
        .assert_forbidden();

    Ok(())
}
