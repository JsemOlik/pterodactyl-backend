use app::models::{Allocation, Location, Mount, Node, Server, ServerStatus, User};
use laravel::http::client;
use laravel::model::create;
use laravel::testing::prelude::*;

fn wings_token(node: &Node) -> String {
    format!("{}.{}", node.daemon_token_id, node.daemon_token.as_str())
}

fn fixture(name: &str) -> serde_json::Value {
    let path = format!("{}/tests/fixtures/{name}.json", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

struct Paper {
    admin: User,
    node: Node,
    server: serde_json::Value,
}

/// A Paper server on 0.0.0.0:25565 (plus 25566), with the shared maps mount.
async fn paper(app: &Application) -> laravel::Result<Paper> {
    let admin = User::factory().admin().create().await?;
    let location = create!(Location::factory() { short: "eu-west" }).await?;
    let node = create!(Node::factory() { location: &location }).await?;
    let primary =
        create!(Allocation::factory() { node: &node, ip: "0.0.0.0".parse::<std::net::IpAddr>().unwrap(), port: 25565 })
            .await?;
    let extra =
        create!(Allocation::factory() { node: &node, ip: "0.0.0.0".parse::<std::net::IpAddr>().unwrap(), port: 25566 })
            .await?;

    let egg = app
        .post("/api/v1/admin/eggs/import")
        .acting_as(&admin)
        .json(fixture("eggs/paper"))
        .await
        .json();
    let _http = client::fake().with("*/api/servers", 202);
    let server = app
        .post("/api/v1/admin/servers")
        .acting_as(&admin)
        .json(json!({
            "name": "Survival",
            "description": "Our world",
            "owner_id": admin.id,
            "egg_id": egg["id"],
            "memory": 2048,
            "swap": -1,
            "disk": 10240,
            "cpu": 200,
            "threads": "0-1",
            "allocation_limit": 3,
            "allocation_id": primary.id,
            "additional_allocation_ids": [extra.id],
            "environment": { "MINECRAFT_VERSION": "1.21.4" },
        }))
        .await
        .json();

    let mount =
        create!(Mount::factory() { source: "/mnt/maps", target: "/home/container/maps", read_only: true }).await?;
    Server::find_or_fail(server["id"].as_u64().unwrap())
        .await?
        .mounts()
        .attach([mount.id])
        .await?;

    Ok(Paper { admin, node, server })
}

fn uuid(paper: &Paper) -> String {
    paper.server["uuid"].as_str().unwrap().to_owned()
}

#[laravel::test]
async fn wings_gets_the_server_configuration(app: Application) -> laravel::Result<()> {
    let paper = paper(&app).await?;
    let uuid = uuid(&paper);
    let server = Server::find_or_fail(paper.server["id"].as_u64().unwrap()).await?;
    let egg_uuid = app::models::Egg::find_or_fail(server.egg_id).await?.uuid.to_string();
    let startup =
        "java -Xms128M -XX:MaxRAMPercentage=95.0 -Dterminal.jline=false -Dterminal.ansi=true -jar {{SERVER_JARFILE}}";

    let expected = json!({
        "uuid": uuid,
        "settings": {
            "uuid": uuid,
            "meta": { "name": "Survival", "description": "Our world" },
            "suspended": false,
            "environment": {
                "MINECRAFT_VERSION": "1.21.4",
                "SERVER_JARFILE": "server.jar",
                "DL_PATH": "",
                "BUILD_NUMBER": "latest",
                "STARTUP": startup,
                "P_SERVER_LOCATION": "eu-west",
                "P_SERVER_UUID": uuid,
                "P_SERVER_ALLOCATION_LIMIT": "3",
            },
            "invocation": startup,
            "skip_egg_scripts": false,
            "build": {
                "memory_limit": 2048,
                "swap": -1,
                "io_weight": 500,
                "cpu_limit": 200,
                "threads": "0-1",
                "disk_space": 10240,
                "oom_disabled": true,
            },
            "container": { "image": "ghcr.io/pterodactyl/yolks:java_25", "requires_rebuild": false },
            "allocations": {
                "force_outgoing_ip": false,
                "default": { "ip": "0.0.0.0", "port": 25565 },
                "mappings": { "0.0.0.0": [25565, 25566] },
            },
            "mounts": [{ "source": "/mnt/maps", "target": "/home/container/maps", "read_only": true }],
            "egg": { "id": egg_uuid, "file_denylist": [] },
        },
        "process_configuration": {
            "startup": { "done": [")! For help, type "], "user_interaction": [], "strip_ansi": false },
            "stop": { "type": "command", "value": "stop" },
            "configs": [{
                "parser": "properties",
                "file": "server.properties",
                "replace": [
                    { "match": "server-ip", "replace_with": "0.0.0.0" },
                    { "match": "query.port", "replace_with": "25565" },
                    { "match": "server-port", "replace_with": "25565" },
                ],
            }],
        },
    });

    app.get(format!("/api/remote/servers/{uuid}"))
        .token(wings_token(&paper.node))
        .header("accept", "application/json")
        .await
        .assert_ok()
        .assert_exact_json(&expected);

    // The same server, found by its short id, and in the node's list.
    app.get(format!("/api/remote/servers/{}", &uuid[..8]))
        .token(wings_token(&paper.node))
        .header("accept", "application/json")
        .await
        .assert_ok();
    app.get("/api/remote/servers?page=0&per_page=50")
        .token(wings_token(&paper.node))
        .header("accept", "application/json")
        .await
        .assert_ok()
        .assert_exact_json(json!({
            "data": [expected],
            "meta": { "current_page": 1, "from": 1, "last_page": 1, "per_page": 50, "to": 1, "total": 1 },
        }));

    Ok(())
}

#[laravel::test]
async fn other_nodes_dont_get_the_server(app: Application) -> laravel::Result<()> {
    let paper = paper(&app).await?;
    let other = Node::factory().create().await?;

    app.get(format!("/api/remote/servers/{}", uuid(&paper)))
        .token(wings_token(&other))
        .header("accept", "application/json")
        .await
        .assert_forbidden();
    app.get("/api/remote/servers")
        .token(wings_token(&other))
        .header("accept", "application/json")
        .await
        .assert_json_path("meta.total", json!(0));

    Ok(())
}

#[laravel::test]
async fn wings_gets_the_install_script_and_reports_back(app: Application) -> laravel::Result<()> {
    let paper = paper(&app).await?;
    let uuid = uuid(&paper);
    let token = wings_token(&paper.node);

    let script: serde_json::Value = app
        .get(format!("/api/remote/servers/{uuid}/install"))
        .token(&token)
        .header("accept", "application/json")
        .await
        .assert_ok()
        .json();
    assert_eq!(script["container_image"], "ghcr.io/pterodactyl/installers:alpine");
    assert_eq!(script["entrypoint"], "ash");
    assert!(script["script"].as_str().unwrap().contains("Paper Installation Script"));

    app.post(format!("/api/remote/servers/{uuid}/install"))
        .token(&token)
        .header("accept", "application/json")
        .json(json!({ "successful": true, "reinstall": false }))
        .await
        .assert_no_content();
    let server = Server::find_or_fail(paper.server["id"].as_u64().unwrap()).await?;
    assert_eq!(server.status, None);
    assert!(server.is_installed());

    app.post(format!("/api/remote/servers/{uuid}/install"))
        .token(&token)
        .header("accept", "application/json")
        .json(json!({ "successful": false, "reinstall": true }))
        .await
        .assert_no_content();
    let server = Server::find_or_fail(server.id).await?;
    assert_eq!(server.status, Some(ServerStatus::ReinstallFailed));

    Ok(())
}

#[laravel::test]
async fn a_suspended_server_stays_suspended_after_installing(app: Application) -> laravel::Result<()> {
    let paper = paper(&app).await?;
    let mut server = Server::find_or_fail(paper.server["id"].as_u64().unwrap()).await?;
    laravel::model::update!(server {
        status: Some(ServerStatus::Suspended)
    })
    .await?;

    app.post(format!("/api/remote/servers/{}/install", uuid(&paper)))
        .token(wings_token(&paper.node))
        .header("accept", "application/json")
        .json(json!({ "successful": false }))
        .await
        .assert_no_content();

    assert_eq!(
        Server::find_or_fail(server.id).await?.status,
        Some(ServerStatus::Suspended)
    );

    Ok(())
}

#[laravel::test]
async fn a_reset_finishes_interrupted_installs(app: Application) -> laravel::Result<()> {
    let paper = paper(&app).await?;
    let id = paper.server["id"].as_u64().unwrap();
    assert_eq!(Server::find_or_fail(id).await?.status, Some(ServerStatus::Installing));

    app.post("/api/remote/servers/reset")
        .token(wings_token(&paper.node))
        .header("accept", "application/json")
        .header("content-type", "application/json")
        .body("null")
        .await
        .assert_no_content();

    assert_eq!(Server::find_or_fail(id).await?.status, None);
    let _ = paper.admin;

    Ok(())
}
