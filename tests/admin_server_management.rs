use app::models::{Allocation, Egg, EggVariable, Node, Server, ServerStatus, ServerVariable, User};
use laravel::http::Method;
use laravel::http::client;
use laravel::model::create;
use laravel::testing::prelude::*;

struct Setup {
    admin: User,
    node: Node,
    server: Server,
}

/// An installed server on 25565, with a `MAX_PLAYERS` variable set to 50.
async fn setup() -> laravel::Result<Setup> {
    let admin = User::factory().admin().create().await?;
    let node = Node::factory().create().await?;
    let egg = Egg::factory().create().await?;
    let players = create!(EggVariable::factory() {
        egg: &egg,
        name: "Max Players",
        env_variable: "MAX_PLAYERS",
        default_value: "20",
        rules: "required|integer|between:1,100",
    })
    .await?;
    let allocation = create!(Allocation::factory() { node: &node, port: 25565 }).await?;
    let server = create!(Server::factory() { node: &node, egg: &egg, allocation: &allocation, owner: &admin }).await?;
    Allocation::query()
        .filter(Allocation::id.eq(allocation.id))
        .update()
        .server_id(Some(server.id))
        .await?;
    create!(ServerVariable {
        server_id: server.id,
        variable_id: players.id,
        value: "50"
    })
    .await?;

    Ok(Setup { admin, node, server })
}

fn build(primary: u64) -> serde_json::Value {
    json!({
        "memory": 4096, "swap": -1, "disk": 10240, "io": 700, "cpu": 150, "threads": "0-1",
        "oom_disabled": false, "allocation_limit": 2, "database_limit": 1, "backup_limit": 3,
        "allocation_id": primary,
    })
}

fn merge(mut base: serde_json::Value, extra: serde_json::Value) -> serde_json::Value {
    for (key, value) in extra.as_object().unwrap() {
        base[key] = value.clone();
    }
    base
}

fn synced_with(http: &client::HttpFake, server: &Server) {
    let path = format!("/api/servers/{}/sync", server.uuid);
    http.assert_sent(|request| request.method() == Method::POST && request.url().ends_with(&path));
}

#[laravel::test]
async fn details_are_changed_and_synced(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let owner = User::factory().create().await?;
    let http = client::fake().with("*/sync", 204);

    app.patch(format!("/api/v1/admin/servers/{}", setup.server.id))
        .acting_as(&setup.admin)
        .json(json!({ "name": "Creative", "description": "Builds", "external_id": "whmcs-7", "owner_id": owner.id }))
        .await
        .assert_ok()
        .assert_json_path("wings_synced", json!(true))
        .assert_json_path("server.name", json!("Creative"))
        .assert_json_path("server.external_id", json!("whmcs-7"))
        .assert_json_path("server.owner.id", json!(owner.id));
    synced_with(&http, &setup.server);

    let other = create!(Server::factory() { external_id: Some("taken".to_owned()) }).await?;
    app.patch(format!("/api/v1/admin/servers/{}", setup.server.id))
        .acting_as(&setup.admin)
        .json(json!({ "name": "Creative", "external_id": "taken", "owner_id": owner.id }))
        .await
        .assert_invalid_messages(&[("external_id", "The external id has already been taken.")]);
    // Its own external id is fine.
    app.patch(format!("/api/v1/admin/servers/{}", other.id))
        .acting_as(&setup.admin)
        .json(json!({ "name": "Other", "external_id": "taken", "owner_id": owner.id }))
        .await
        .assert_ok();

    Ok(())
}

#[laravel::test]
async fn changes_are_saved_when_wings_is_down(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let _http = client::fake().with("*", client::failed_connection());

    app.patch(format!("/api/v1/admin/servers/{}", setup.server.id))
        .acting_as(&setup.admin)
        .json(json!({ "name": "Creative", "owner_id": setup.admin.id }))
        .await
        .assert_ok()
        .assert_json_path("wings_synced", json!(false))
        .assert_json_path("server.name", json!("Creative"));

    Ok(())
}

#[laravel::test]
async fn build_limits_and_allocations_change(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let http = client::fake().with("*/sync", 204);
    let primary = setup.server.allocation_id;
    let extra = create!(Allocation::factory() { node: &setup.node, port: 25566 }).await?;

    let response = app
        .put(format!("/api/v1/admin/servers/{}/build", setup.server.id))
        .acting_as(&setup.admin)
        .json(merge(build(extra.id), json!({ "add_allocation_ids": [extra.id] })))
        .await;
    response.assert_ok();
    let server = &response.json()["server"];
    assert_eq!(server["memory"], 4096);
    assert_eq!(server["swap"], -1);
    assert_eq!(server["threads"], "0-1");
    assert_eq!(server["oom_disabled"], false);
    let allocations: Vec<(u64, bool)> = server["allocations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| (a["port"].as_u64().unwrap(), a["primary"].as_bool().unwrap()))
        .collect();
    assert_eq!(allocations, vec![(25566, true), (25565, false)]);
    synced_with(&http, &setup.server);

    app.put(format!("/api/v1/admin/servers/{}/build", setup.server.id))
        .acting_as(&setup.admin)
        .json(merge(build(extra.id), json!({ "remove_allocation_ids": [primary] })))
        .await
        .assert_ok();
    assert_eq!(Allocation::find_or_fail(primary).await?.server_id, None);

    Ok(())
}

#[laravel::test]
async fn build_allocations_are_checked(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let _http = client::fake().with("*/sync", 204);
    let primary = setup.server.allocation_id;
    let free = create!(Allocation::factory() { node: &setup.node, port: 25566 }).await?;
    let elsewhere = Allocation::factory().create().await?;
    let url = format!("/api/v1/admin/servers/{}/build", setup.server.id);

    app.put(&url)
        .acting_as(&setup.admin)
        .json(merge(build(primary), json!({ "remove_allocation_ids": [primary] })))
        .await
        .assert_invalid_messages(&[("remove_allocation_ids.0", "The primary allocation can't be removed.")]);
    app.put(&url)
        .acting_as(&setup.admin)
        .json(build(free.id))
        .await
        .assert_invalid_messages(&[(
            "allocation_id",
            "The primary allocation must be one of the server's allocations.",
        )]);
    app.put(&url)
        .acting_as(&setup.admin)
        .json(merge(build(primary), json!({ "add_allocation_ids": [elsewhere.id] })))
        .await
        .assert_invalid_messages(&[("add_allocation_ids.0", "This allocation is on another node.")]);
    app.put(&url)
        .acting_as(&setup.admin)
        .json(merge(build(primary), json!({ "remove_allocation_ids": [free.id] })))
        .await
        .assert_invalid_messages(&[("remove_allocation_ids.0", "This allocation isn't the server's.")]);

    Ok(())
}

#[laravel::test]
async fn startup_keeps_variables_unless_the_egg_changes(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let _http = client::fake().with("*/sync", 204);
    let url = format!("/api/v1/admin/servers/{}/startup", setup.server.id);
    let startup = json!({ "startup": "java -jar paper.jar", "image": "ghcr.io/pterodactyl/yolks:java_25", "egg_id": setup.server.egg_id });

    let response = app.put(&url).acting_as(&setup.admin).json(startup.clone()).await;
    response.assert_ok();
    assert_eq!(response.json()["server"]["startup"], "java -jar paper.jar");
    assert_eq!(response.json()["server"]["variables"][0]["value"], "50");

    app.put(&url)
        .acting_as(&setup.admin)
        .json(merge(
            startup.clone(),
            json!({ "environment": { "MAX_PLAYERS": "500" } }),
        ))
        .await
        .assert_invalid_messages(&[(
            "environment.MAX_PLAYERS",
            "The Max Players field must be between 1 and 100.",
        )]);

    let other = Egg::factory().create().await?;
    create!(EggVariable::factory() { egg: &other, env_variable: "VERSION", default_value: "latest" }).await?;
    let response = app
        .put(&url)
        .acting_as(&setup.admin)
        .json(merge(startup, json!({ "egg_id": other.id })))
        .await;
    response.assert_ok();
    assert_eq!(response.json()["server"]["egg"]["id"], other.id);
    let variables = response.json()["server"]["variables"].clone();
    assert_eq!(variables.as_array().unwrap().len(), 1);
    assert_eq!(variables[0]["env_variable"], "VERSION");
    assert_eq!(ServerVariable::query().count().await?, 1);

    Ok(())
}

#[laravel::test]
async fn servers_are_suspended_and_unsuspended(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let http = client::fake().with("*/sync", 204);
    let url = format!("/api/v1/admin/servers/{}/suspension", setup.server.id);

    app.put(&url)
        .acting_as(&setup.admin)
        .await
        .assert_ok()
        .assert_json_path("status", json!("suspended"));
    synced_with(&http, &setup.server);

    app.delete(&url)
        .acting_as(&setup.admin)
        .await
        .assert_ok()
        .assert_json_path("status", json!(null));

    Ok(())
}

#[laravel::test]
async fn suspension_needs_wings(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let _http = client::fake().with("*", client::failed_connection());

    app.put(format!("/api/v1/admin/servers/{}/suspension", setup.server.id))
        .acting_as(&setup.admin)
        .await
        .assert_status(502);

    assert_eq!(Server::find_or_fail(setup.server.id).await?.status, None);

    Ok(())
}

#[laravel::test]
async fn installing_servers_cant_be_suspended(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    Server::query()
        .filter(Server::id.eq(setup.server.id))
        .update()
        .status(Some(ServerStatus::Installing))
        .await?;

    app.put(format!("/api/v1/admin/servers/{}/suspension", setup.server.id))
        .acting_as(&setup.admin)
        .await
        .assert_status(409);

    Ok(())
}

#[laravel::test]
async fn servers_are_reinstalled(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let http = client::fake().with("*/reinstall", 202);

    app.post(format!("/api/v1/admin/servers/{}/reinstall", setup.server.id))
        .acting_as(&setup.admin)
        .await
        .assert_status(202)
        .assert_json_path("status", json!("installing"));

    let path = format!("/api/servers/{}/reinstall", setup.server.uuid);
    http.assert_sent(|request| request.method() == Method::POST && request.url().ends_with(&path));

    // Already installing.
    app.post(format!("/api/v1/admin/servers/{}/reinstall", setup.server.id))
        .acting_as(&setup.admin)
        .await
        .assert_status(409);

    Ok(())
}

#[laravel::test]
async fn a_failed_reinstall_changes_nothing(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let _http = client::fake().with("*", client::failed_connection());

    app.post(format!("/api/v1/admin/servers/{}/reinstall", setup.server.id))
        .acting_as(&setup.admin)
        .await
        .assert_status(502);

    assert_eq!(Server::find_or_fail(setup.server.id).await?.status, None);

    Ok(())
}

#[laravel::test]
async fn suspended_servers_arent_reinstalled(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    Server::query()
        .filter(Server::id.eq(setup.server.id))
        .update()
        .status(Some(ServerStatus::Suspended))
        .await?;

    app.post(format!("/api/v1/admin/servers/{}/reinstall", setup.server.id))
        .acting_as(&setup.admin)
        .await
        .assert_status(409);

    Ok(())
}
