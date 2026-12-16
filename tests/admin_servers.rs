use app::models::{Allocation, Egg, EggVariable, Node, Server, ServerStatus, ServerVariable, User};
use laravel::http::Method;
use laravel::http::client;
use laravel::model::create;
use laravel::testing::prelude::*;

struct Setup {
    admin: User,
    node: Node,
    egg: Egg,
    allocation: Allocation,
}

async fn setup() -> laravel::Result<Setup> {
    let admin = User::factory().admin().create().await?;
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
    create!(EggVariable::factory() {
        egg: &egg,
        name: "Max Players",
        env_variable: "MAX_PLAYERS",
        default_value: "20",
        rules: "required|integer|between:1,100",
        sort_order: 1,
    })
    .await?;
    let allocation = create!(Allocation::factory() { node: &node, port: 25565 }).await?;

    Ok(Setup {
        admin,
        node,
        egg,
        allocation,
    })
}

fn input(setup: &Setup) -> serde_json::Value {
    json!({
        "name": "Survival",
        "owner_id": setup.admin.id,
        "egg_id": setup.egg.id,
        "memory": 1024,
        "disk": 5120,
        "allocation_id": setup.allocation.id,
        "environment": { "MAX_PLAYERS": "50" },
    })
}

fn merge(mut base: serde_json::Value, extra: serde_json::Value) -> serde_json::Value {
    for (key, value) in extra.as_object().unwrap() {
        base[key] = value.clone();
    }
    base
}

#[laravel::test]
async fn a_server_is_created_and_wings_installs_it(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let http = client::fake().with("*/api/servers", 202);

    let response = app
        .post("/api/v1/admin/servers")
        .acting_as(&setup.admin)
        .json(merge(input(&setup), json!({ "start_on_completion": true })))
        .await;

    response.assert_created();
    let server: serde_json::Value = response.json();
    assert_eq!(server["name"], "Survival");
    assert_eq!(server["status"], "installing");
    assert_eq!(server["node"]["id"], setup.node.id);
    // The egg's first image and its startup command are the defaults.
    assert_eq!(server["image"], "ghcr.io/pterodactyl/yolks:java_21");
    assert_eq!(server["startup"], setup.egg.startup);
    assert_eq!(server["io"], 500);
    assert_eq!(server["oom_disabled"], true);
    assert_eq!(server["allocations"][0]["port"], 25565);
    assert_eq!(server["allocations"][0]["primary"], true);
    let values: Vec<(&str, &str)> = server["variables"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| (v["env_variable"].as_str().unwrap(), v["value"].as_str().unwrap()))
        .collect();
    assert_eq!(values, vec![("SERVER_JARFILE", "server.jar"), ("MAX_PLAYERS", "50")]);

    let uuid = server["uuid"].as_str().unwrap().to_owned();
    assert_eq!(uuid.chars().nth(14), Some('4'), "Wings only accepts version 4 UUIDs");
    assert_eq!(server["short_id"], &uuid[..8]);
    http.assert_sent(|request| {
        request.method() == Method::POST
            && request.url().ends_with("/api/servers")
            && request.data() == json!({ "uuid": uuid, "start_on_completion": true })
    });

    let allocation = Allocation::find_or_fail(setup.allocation.id).await?;
    assert_eq!(allocation.server_id, Some(server["id"].as_u64().unwrap()));
    assert_eq!(ServerVariable::query().count().await?, 2);

    Ok(())
}

#[laravel::test]
async fn variables_are_checked_against_the_egg_rules(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let http = client::fake();

    app.post("/api/v1/admin/servers")
        .acting_as(&setup.admin)
        .json(merge(
            input(&setup),
            json!({ "environment": { "SERVER_JARFILE": "server.zip", "MAX_PLAYERS": "500" } }),
        ))
        .await
        .assert_unprocessable()
        .assert_invalid_messages(&[(
            "environment.SERVER_JARFILE",
            "The Server Jar File field format is invalid.",
        )])
        .assert_invalid_messages(&[(
            "environment.MAX_PLAYERS",
            "The Max Players field must be between 1 and 100.",
        )]);

    http.assert_nothing_sent();
    assert_eq!(Server::query().count().await?, 0);

    Ok(())
}

#[laravel::test]
async fn an_allocation_in_use_is_refused(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let _http = client::fake().with("*/api/servers", 202);
    app.post("/api/v1/admin/servers")
        .acting_as(&setup.admin)
        .json(input(&setup))
        .await
        .assert_created();

    app.post("/api/v1/admin/servers")
        .acting_as(&setup.admin)
        .json(input(&setup))
        .await
        .assert_unprocessable()
        .assert_json_path("errors.allocation_id", json!(["Another server uses this allocation."]));

    Ok(())
}

#[laravel::test]
async fn additional_allocations_must_be_on_the_same_node(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let _http = client::fake().with("*/api/servers", 202);
    let elsewhere = Allocation::factory().create().await?;
    let extra = create!(Allocation::factory() { node: &setup.node, port: 25566 }).await?;

    app.post("/api/v1/admin/servers")
        .acting_as(&setup.admin)
        .json(merge(
            input(&setup),
            json!({ "additional_allocation_ids": [extra.id, elsewhere.id] }),
        ))
        .await
        .assert_unprocessable()
        .assert_invalid_messages(&[("additional_allocation_ids.1", "This allocation is on another node.")]);

    let response = app
        .post("/api/v1/admin/servers")
        .acting_as(&setup.admin)
        .json(merge(input(&setup), json!({ "additional_allocation_ids": [extra.id] })))
        .await;
    response.assert_created();
    let ports: Vec<u64> = response.json()["allocations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["port"].as_u64().unwrap())
        .collect();
    assert_eq!(ports, vec![25565, 25566]);

    Ok(())
}

#[laravel::test]
async fn deployment_picks_a_node_with_room(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let _http = client::fake().with("*/api/servers", 202);
    // Full: 4096 MiB with no overallocation, and already running 4000 MiB.
    let full = create!(Node::factory() { public: true, memory: 4096u64, disk: 20480u64 }).await?;
    let used = create!(Allocation::factory() { node: &full, port: 30000 }).await?;
    create!(Server::factory() { node: &full, allocation: &used, egg: &setup.egg, memory: 4000u64 }).await?;
    create!(Allocation::factory() { node: &full, port: 30001 }).await?;
    // Private nodes are never picked.
    let private = create!(Node::factory() { public: false, memory: 99999u64, disk: 99999u64 }).await?;
    create!(Allocation::factory() { node: &private, port: 30002 }).await?;

    let mut body = input(&setup);
    body.as_object_mut().unwrap().remove("allocation_id");
    let body = merge(body, json!({ "deployment": { "location_ids": [] } }));

    let response = app
        .post("/api/v1/admin/servers")
        .acting_as(&setup.admin)
        .json(body.clone())
        .await;
    response.assert_created();
    assert_eq!(response.json()["node"]["id"], setup.node.id);

    // Now every node with room is out of free allocations.
    app.post("/api/v1/admin/servers")
        .acting_as(&setup.admin)
        .json(body)
        .await
        .assert_unprocessable()
        .assert_invalid_messages(&[(
            "deployment.location_ids",
            "The nodes with room have no free allocations.",
        )]);

    Ok(())
}

#[laravel::test]
async fn deployment_needs_a_node_with_room(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let mut body = input(&setup);
    body.as_object_mut().unwrap().remove("allocation_id");

    app.post("/api/v1/admin/servers")
        .acting_as(&setup.admin)
        .json(merge(
            body,
            json!({ "memory": 999999, "deployment": { "location_ids": [] } }),
        ))
        .await
        .assert_unprocessable()
        .assert_invalid_messages(&[(
            "deployment.location_ids",
            "No public node in these locations has enough memory and disk left.",
        )]);

    Ok(())
}

#[laravel::test]
async fn nothing_is_created_when_wings_is_down(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let _http = client::fake().with("*", client::failed_connection());

    app.post("/api/v1/admin/servers")
        .acting_as(&setup.admin)
        .json(input(&setup))
        .await
        .assert_status(502);

    assert_eq!(Server::query().count().await?, 0);
    assert_eq!(ServerVariable::query().count().await?, 0);
    assert_eq!(Allocation::find_or_fail(setup.allocation.id).await?.server_id, None);

    Ok(())
}

#[laravel::test]
async fn servers_are_listed_and_shown(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let _http = client::fake().with("*/api/servers", 202);
    let created: serde_json::Value = app
        .post("/api/v1/admin/servers")
        .acting_as(&setup.admin)
        .json(input(&setup))
        .await
        .json();
    let id = created["id"].as_u64().unwrap();

    let list: serde_json::Value = app
        .get("/api/v1/admin/servers?search=surv")
        .acting_as(&setup.admin)
        .await
        .assert_ok()
        .json();
    assert_eq!(list["total"], 1);
    assert_eq!(list["data"][0]["owner"]["username"], setup.admin.username);
    assert_eq!(list["data"][0]["allocation"]["port"], 25565);

    let short = created["short_id"].as_str().unwrap();
    let list: serde_json::Value = app
        .get(format!("/api/v1/admin/servers?search={short}"))
        .acting_as(&setup.admin)
        .await
        .json();
    assert_eq!(list["total"], 1);

    app.get(format!("/api/v1/admin/servers/{id}"))
        .acting_as(&setup.admin)
        .await
        .assert_ok()
        .assert_json_path("name", json!("Survival"));

    Ok(())
}

#[laravel::test]
async fn deleting_a_server_removes_it_from_wings(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let http = client::fake().with("*/api/servers", 202).with("*/api/servers/*", 204);
    let created: serde_json::Value = app
        .post("/api/v1/admin/servers")
        .acting_as(&setup.admin)
        .json(input(&setup))
        .await
        .json();
    let id = created["id"].as_u64().unwrap();

    app.delete(format!("/api/v1/admin/servers/{id}"))
        .acting_as(&setup.admin)
        .await
        .assert_no_content();

    let uuid = created["uuid"].as_str().unwrap().to_owned();
    http.assert_sent(|request| {
        request.method() == Method::DELETE && request.url().ends_with(&format!("/api/servers/{uuid}"))
    });
    assert_eq!(Server::query().count().await?, 0);
    assert_eq!(ServerVariable::query().count().await?, 0);
    assert_eq!(Allocation::find_or_fail(setup.allocation.id).await?.server_id, None);

    Ok(())
}

#[laravel::test]
async fn a_server_can_be_force_deleted_when_wings_is_down(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let server =
        create!(Server::factory() { node: &setup.node, allocation: &setup.allocation, egg: &setup.egg }).await?;
    let _http = client::fake().with("*", client::failed_connection());

    app.delete(format!("/api/v1/admin/servers/{}", server.id))
        .acting_as(&setup.admin)
        .await
        .assert_status(502);
    assert_eq!(Server::query().count().await?, 1);

    app.delete(format!("/api/v1/admin/servers/{}?force=true", server.id))
        .acting_as(&setup.admin)
        .await
        .assert_no_content();
    assert_eq!(Server::query().count().await?, 0);

    Ok(())
}

#[laravel::test]
async fn nodes_and_eggs_with_servers_are_kept(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    create!(Server::factory() { node: &setup.node, allocation: &setup.allocation, egg: &setup.egg }).await?;

    app.delete(format!("/api/v1/admin/nodes/{}", setup.node.id))
        .acting_as(&setup.admin)
        .await
        .assert_status(409);
    app.delete(format!("/api/v1/admin/eggs/{}", setup.egg.id))
        .acting_as(&setup.admin)
        .await
        .assert_status(409);

    Ok(())
}

#[laravel::test]
async fn only_admins_manage_servers(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let user = User::factory().create().await?;

    app.get("/api/v1/admin/servers")
        .acting_as(&user)
        .await
        .assert_forbidden();
    app.post("/api/v1/admin/servers")
        .acting_as(&user)
        .json(input(&setup))
        .await
        .assert_forbidden();
    assert!(
        Server::query()
            .filter(Server::status.eq(ServerStatus::Installing))
            .get()
            .await?
            .is_empty()
    );

    Ok(())
}
