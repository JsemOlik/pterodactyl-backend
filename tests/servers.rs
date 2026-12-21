use app::models::{
    ActivityLog, Allocation, Egg, EggIcon, EggVariable, Node, Server, ServerStatus, ServerVariable, Subuser, User,
};
use app::permissions::Permission;
use jsonwebtoken::{DecodingKey, Validation, decode};
use laravel::db::Json;
use laravel::http::Method;
use laravel::http::client;
use laravel::http::client::Attachment;
use laravel::model::{create, update};
use laravel::storage;
use laravel::testing::prelude::*;

struct Setup {
    owner: User,
    node: Node,
    server: Server,
}

/// A running Paper-like server owned by `owner`, on 0.0.0.0:25565, with an editable, a read-only, and a hidden
/// variable.
async fn setup() -> laravel::Result<Setup> {
    let owner = User::factory().create().await?;
    let node = create!(Node::factory() { fqdn: "node.example.com", daemon_listen: 8080, daemon_sftp: 2022 }).await?;
    let egg = Egg::factory().create().await?;
    let jar = create!(EggVariable::factory() {
        egg: &egg,
        name: "Server Jar File",
        env_variable: "SERVER_JARFILE",
        default_value: "server.jar",
        rules: r"required|regex:/^([\w\d._-]+)(\.jar)$/",
        user_viewable: true,
        user_editable: true,
    })
    .await?;
    create!(EggVariable::factory() {
        egg: &egg,
        name: "Version",
        env_variable: "VERSION",
        default_value: "latest",
        user_viewable: true,
        user_editable: false,
        sort_order: 1,
    })
    .await?;
    create!(EggVariable::factory() {
        egg: &egg,
        name: "Secret",
        env_variable: "SECRET",
        default_value: "hunter2",
        user_viewable: false,
        user_editable: false,
        sort_order: 2,
    })
    .await?;
    let allocation = create!(Allocation::factory() {
        node: &node,
        ip: "0.0.0.0".parse::<std::net::IpAddr>().unwrap(),
        port: 25565,
    })
    .await?;
    let server = create!(Server::factory() {
        node: &node,
        egg: &egg,
        allocation: &allocation,
        owner: &owner,
        name: "Survival",
        startup: "java -Xmx{{SERVER_MEMORY}}M -jar {{SERVER_JARFILE}} --port {{SERVER_PORT}} --key {{SECRET}}",
        memory: 2048u64,
        allocation_limit: 2,
    })
    .await?;
    Allocation::query()
        .filter(Allocation::id.eq(allocation.id))
        .update()
        .server_id(Some(server.id))
        .await?;
    create!(ServerVariable {
        server_id: server.id,
        variable_id: jar.id,
        value: "paper.jar"
    })
    .await?;

    Ok(Setup { owner, node, server })
}

fn url(server: &Server, path: &str) -> String {
    format!("/api/v1/servers/{}{path}", server.uuid)
}

async fn set_status(server: &Server, status: Option<ServerStatus>) -> laravel::Result<()> {
    Server::query()
        .filter(Server::id.eq(server.id))
        .update()
        .status(status)
        .await?;
    Ok(())
}

#[laravel::test]
async fn users_see_their_own_servers(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let stranger = User::factory().create().await?;
    let admin = User::factory().admin().create().await?;

    let list = app
        .get("/api/v1/servers")
        .acting_as(&setup.owner)
        .await
        .assert_ok()
        .json();
    assert_eq!(list["total"], 1);
    let server = &list["data"][0];
    assert_eq!(server["name"], "Survival");
    assert_eq!(server["is_owner"], true);
    assert_eq!(server["permissions"], json!(["*"]));
    assert_eq!(server["sftp"], json!({ "host": "node.example.com", "port": 2022 }));
    assert_eq!(server["allocation"]["port"], 25565);
    assert_eq!(server["limits"]["memory"], 2048);

    app.get("/api/v1/servers")
        .acting_as(&stranger)
        .await
        .assert_json_path("total", json!(0));
    app.get("/api/v1/servers")
        .acting_as(&admin)
        .await
        .assert_json_path("total", json!(0));
    app.get("/api/v1/servers?scope=all")
        .acting_as(&admin)
        .await
        .assert_json_path("total", json!(1));
    // Only root admins see everything.
    app.get("/api/v1/servers?scope=all")
        .acting_as(&stranger)
        .await
        .assert_json_path("total", json!(0));

    let short = &setup.server.short_id;
    app.get(format!("/api/v1/servers?search={short}"))
        .acting_as(&setup.owner)
        .await
        .assert_json_path("total", json!(1));
    app.get("/api/v1/servers?search=creative")
        .acting_as(&setup.owner)
        .await
        .assert_json_path("total", json!(0));

    Ok(())
}

#[laravel::test]
async fn servers_are_found_by_uuid_or_short_id(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let stranger = User::factory().create().await?;
    let admin = User::factory().admin().create().await?;

    app.get(url(&setup.server, ""))
        .acting_as(&setup.owner)
        .await
        .assert_ok();
    app.get(format!("/api/v1/servers/{}", setup.server.short_id))
        .acting_as(&setup.owner)
        .await
        .assert_ok()
        .assert_json_path("uuid", json!(setup.server.uuid))
        .assert_json_path("egg_icon", json!(null));
    app.get("/api/v1/servers/nonsense")
        .acting_as(&setup.owner)
        .await
        .assert_not_found();
    // Someone else's server doesn't exist, as far as they can tell.
    app.get(url(&setup.server, ""))
        .acting_as(&stranger)
        .await
        .assert_not_found();
    app.get(url(&setup.server, ""))
        .acting_as(&admin)
        .await
        .assert_ok()
        .assert_json_path("is_owner", json!(false))
        .assert_json_path(
            "permissions",
            json!([
                "*",
                "admin.websocket.errors",
                "admin.websocket.install",
                "admin.websocket.transfer"
            ]),
        );

    // A suspended server can still be looked at, but not used.
    set_status(&setup.server, Some(ServerStatus::Suspended)).await?;
    app.get(url(&setup.server, ""))
        .acting_as(&setup.owner)
        .await
        .assert_ok()
        .assert_json_path("status", json!("suspended"));
    app.get(url(&setup.server, "/startup"))
        .acting_as(&setup.owner)
        .await
        .assert_status(409);

    Ok(())
}

#[derive(serde::Deserialize)]
struct Claims {
    iat: i64,
    exp: i64,
    jti: String,
    scope: String,
    user_uuid: String,
    server_uuid: String,
    permissions: Vec<String>,
}

fn claims(token: &str, node: &Node) -> Claims {
    let validation = Validation {
        validate_aud: false,
        ..Validation::default()
    };
    let key = DecodingKey::from_secret(node.daemon_token.as_str().as_bytes()).unwrap();
    decode::<Claims>(token, &key, &validation)
        .expect("Wings can verify the token")
        .claims
}

#[laravel::test]
async fn the_websocket_token_is_one_wings_accepts(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let before = laravel::now().timestamp().as_second();

    let response = app.get(url(&setup.server, "/websocket")).acting_as(&setup.owner).await;
    response.assert_ok();
    let body = response.json();
    assert_eq!(
        body["socket"],
        format!("wss://node.example.com:8080/api/servers/{}/ws", setup.server.uuid)
    );

    let claims = claims(body["token"].as_str().unwrap(), &setup.node);
    assert_eq!(claims.scope, "websocket");
    assert_eq!(claims.user_uuid, setup.owner.uuid.to_string());
    assert_eq!(claims.server_uuid, setup.server.uuid.to_string());
    assert_eq!(claims.permissions, vec!["*"]);
    assert_eq!(claims.exp - claims.iat, 599);
    // Wings drops tokens issued in the same second as a deny, so `iat` is always after now.
    assert!(claims.iat > before, "iat {} should be after {before}", claims.iat);

    // One jti per user and server, so Wings can deny them all at once.
    let again = app
        .get(url(&setup.server, "/websocket"))
        .acting_as(&setup.owner)
        .await
        .json();
    assert_eq!(
        self::claims(again["token"].as_str().unwrap(), &setup.node).jti,
        claims.jti
    );

    Ok(())
}

#[laravel::test]
async fn admins_can_watch_an_install_but_owners_cant(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let admin = User::factory().admin().create().await?;
    set_status(&setup.server, Some(ServerStatus::Installing)).await?;

    app.get(url(&setup.server, "/websocket"))
        .acting_as(&setup.owner)
        .await
        .assert_status(409);
    let token = app
        .get(url(&setup.server, "/websocket"))
        .acting_as(&admin)
        .await
        .assert_ok()
        .json();
    assert!(
        claims(token["token"].as_str().unwrap(), &setup.node)
            .permissions
            .contains(&"admin.websocket.install".to_owned())
    );

    set_status(&setup.server, Some(ServerStatus::Suspended)).await?;
    app.get(url(&setup.server, "/websocket"))
        .acting_as(&admin)
        .await
        .assert_status(409);

    Ok(())
}

#[laravel::test]
async fn resources_come_from_wings(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let http = client::fake().with(
        &format!("*/api/servers/{}", setup.server.uuid),
        json!({
            "state": "running",
            "is_suspended": false,
            "utilization": {
                "memory_bytes": 1048576, "memory_limit_bytes": 2147483648u64, "cpu_absolute": 12.5,
                "network": { "rx_bytes": 10, "tx_bytes": 20 }, "uptime": 60000, "state": "running", "disk_bytes": 4096,
            },
            "configuration": {},
        }),
    );

    app.get(url(&setup.server, "/resources"))
        .acting_as(&setup.owner)
        .await
        .assert_ok()
        .assert_exact_json(json!({
            "current_state": "running",
            "is_suspended": false,
            "resources": {
                "memory_bytes": 1048576, "memory_limit_bytes": 2147483648u64, "cpu_absolute": 12.5, "disk_bytes": 4096,
                "network_rx_bytes": 10, "network_tx_bytes": 20, "uptime": 60000,
            },
        }));
    // The server list polls this, so Wings is asked at most every 20 seconds.
    app.get(url(&setup.server, "/resources"))
        .acting_as(&setup.owner)
        .await
        .assert_ok();
    http.assert_sent_count(1);

    Ok(())
}

#[laravel::test]
async fn power_and_commands_go_to_wings(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let http = client::fake().with("*/power", 202).with("*/commands", 204);

    app.post(url(&setup.server, "/power"))
        .acting_as(&setup.owner)
        .json(json!({ "signal": "restart" }))
        .await
        .assert_no_content();
    http.assert_sent(|request| {
        request.method() == Method::POST
            && request
                .url()
                .ends_with(&format!("/api/servers/{}/power", setup.server.uuid))
            && request.data() == json!({ "action": "restart" })
    });

    app.post(url(&setup.server, "/command"))
        .acting_as(&setup.owner)
        .json(json!({ "command": "say hi" }))
        .await
        .assert_no_content();
    http.assert_sent(|request| {
        request.url().ends_with("/commands") && request.data() == json!({ "commands": ["say hi"] })
    });

    app.post(url(&setup.server, "/power"))
        .acting_as(&setup.owner)
        .json(json!({ "signal": "explode" }))
        .await
        .assert_unprocessable();

    Ok(())
}

#[laravel::test]
async fn commands_need_a_running_server(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let _http = client::fake().with(
        "*/commands",
        client::response()
            .status(502)
            .json(json!({ "error": "Cannot send commands to a stopped server instance." })),
    );

    app.post(url(&setup.server, "/command"))
        .acting_as(&setup.owner)
        .json(json!({ "command": "say hi" }))
        .await
        .assert_status(502)
        .assert_json_path("message", json!("The server has to be running to take commands."));

    Ok(())
}

#[laravel::test]
async fn startup_shows_only_what_the_user_may_see(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;

    let startup = app
        .get(url(&setup.server, "/startup"))
        .acting_as(&setup.owner)
        .await
        .assert_ok()
        .json();
    assert_eq!(
        startup["startup_command"],
        "java -Xmx2048M -jar paper.jar --port 25565 --key [hidden]"
    );
    let variables: Vec<(&str, &str, bool)> = startup["variables"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| {
            (
                v["env_variable"].as_str().unwrap(),
                v["server_value"].as_str().unwrap(),
                v["is_editable"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        variables,
        vec![("SERVER_JARFILE", "paper.jar", true), ("VERSION", "latest", false)]
    );

    Ok(())
}

#[laravel::test]
async fn editable_variables_are_changed_by_the_egg_rules(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let path = url(&setup.server, "/startup/variable");

    app.put(&path)
        .acting_as(&setup.owner)
        .json(json!({ "key": "SERVER_JARFILE", "value": "purpur.jar" }))
        .await
        .assert_ok()
        .assert_json_path("variables.0.server_value", json!("purpur.jar"));

    app.put(&path)
        .acting_as(&setup.owner)
        .json(json!({ "key": "SERVER_JARFILE", "value": "purpur.zip" }))
        .await
        .assert_invalid_messages(&[("value", "The Server Jar File field format is invalid.")]);
    app.put(&path)
        .acting_as(&setup.owner)
        .json(json!({ "key": "VERSION", "value": "1.21" }))
        .await
        .assert_invalid_messages(&[("key", "This variable can't be changed.")]);
    app.put(&path)
        .acting_as(&setup.owner)
        .json(json!({ "key": "SECRET", "value": "mine" }))
        .await
        .assert_invalid_messages(&[("key", "This variable can't be changed.")]);

    Ok(())
}

#[laravel::test]
async fn servers_show_their_eggs_icon(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let mut egg = Egg::find_or_fail(setup.server.egg_id).await?;
    update!(egg {
        icon: Some(EggIcon::Minecraft)
    })
    .await?;

    app.get(url(&setup.server, ""))
        .acting_as(&setup.owner)
        .await
        .assert_ok()
        .assert_json_path("egg_icon", json!("minecraft"))
        .assert_json_path("icon", json!(null));

    Ok(())
}

#[laravel::test]
async fn the_image_can_be_switched_between_the_eggs(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let egg = Egg::find_or_fail(setup.server.egg_id).await?;
    let images: Vec<String> = egg.docker_images.0.iter().map(|image| image.image.clone()).collect();
    let path = url(&setup.server, "/image");

    app.put(&path)
        .acting_as(&setup.owner)
        .json(json!({ "docker_image": "evil/image:latest" }))
        .await
        .assert_invalid_messages(&[("docker_image", "Pick one of the egg's images.")]);
    app.put(&path)
        .acting_as(&setup.owner)
        .json(json!({ "docker_image": images[0] }))
        .await
        .assert_ok()
        .assert_json_path("image", json!(images[0]));

    // An image an administrator set by hand stays.
    Server::query()
        .filter(Server::id.eq(setup.server.id))
        .update()
        .image("custom/image:1")
        .await?;
    app.put(&path)
        .acting_as(&setup.owner)
        .json(json!({ "docker_image": images[0] }))
        .await
        .assert_status(409);

    Ok(())
}

#[laravel::test]
async fn servers_are_renamed_and_reinstalled(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let http = client::fake().with("*/reinstall", 202);

    app.patch(url(&setup.server, ""))
        .acting_as(&setup.owner)
        .json(json!({ "name": "Creative" }))
        .await
        .assert_ok()
        .assert_json_path("name", json!("Creative"))
        .assert_json_path("description", json!(setup.server.description));

    app.post(url(&setup.server, "/reinstall"))
        .acting_as(&setup.owner)
        .await
        .assert_status(202)
        .assert_json_path("status", json!("installing"));
    http.assert_sent(|request| {
        request
            .url()
            .ends_with(&format!("/api/servers/{}/reinstall", setup.server.uuid))
    });

    Ok(())
}

#[laravel::test]
async fn servers_get_an_icon_that_is_served_replaced_and_removed(app: Application) -> laravel::Result<()> {
    let disk = storage::fake("local")?;
    let setup = setup().await?;

    let saved = app
        .post(url(&setup.server, "/icon"))
        .acting_as(&setup.owner)
        .attach("icon", Attachment::fake_image("icon.png", 64, 64))
        .await
        .assert_ok()
        .json();
    let icon = saved["icon"].as_str().unwrap().to_owned();
    let file = Server::find_or_fail(setup.server.id).await?.icon.unwrap();
    assert_eq!(icon, url(&setup.server, &format!("/icon/{file}")));
    disk.assert_exists(&format!("server-icons/{file}")).await;

    app.get(&icon)
        .acting_as(&setup.owner)
        .await
        .assert_ok()
        .assert_header("content-type", "image/png")
        .assert_header("cache-control", "private, max-age=31536000, immutable");
    app.get("/api/v1/servers")
        .acting_as(&setup.owner)
        .await
        .assert_json_path("data.0.icon", json!(icon));

    // Only people who can see the server can load it.
    let stranger = User::factory().create().await?;
    app.get(&icon).acting_as(&stranger).await.assert_not_found();

    // A new icon replaces the file, and the old URL stops working.
    app.post(url(&setup.server, "/icon"))
        .acting_as(&setup.owner)
        .attach("icon", Attachment::fake_image("other.png", 32, 32))
        .await
        .assert_ok();
    disk.assert_missing(&format!("server-icons/{file}")).await;
    app.get(&icon).acting_as(&setup.owner).await.assert_not_found();
    let replacement = Server::find_or_fail(setup.server.id).await?.icon.unwrap();
    assert_ne!(replacement, file);

    app.delete(url(&setup.server, "/icon"))
        .acting_as(&setup.owner)
        .await
        .assert_ok()
        .assert_json_path("icon", json!(null));
    disk.assert_missing(&format!("server-icons/{replacement}")).await;

    Ok(())
}

#[laravel::test]
async fn icons_must_be_images_and_need_the_rename_permission(app: Application) -> laravel::Result<()> {
    let _disk = storage::fake("local")?;
    let setup = setup().await?;

    app.post(url(&setup.server, "/icon"))
        .acting_as(&setup.owner)
        .attach(
            "icon",
            Attachment::from_data("<svg xmlns=\"http://www.w3.org/2000/svg\"/>", "icon.svg"),
        )
        .await
        .assert_unprocessable();

    let helper = User::factory().create().await?;
    create!(Subuser {
        user_id: helper.id,
        server_id: setup.server.id,
        permissions: Json(vec![Permission::WebsocketConnect]),
    })
    .await?;
    app.post(url(&setup.server, "/icon"))
        .acting_as(&helper)
        .attach("icon", Attachment::fake_image("icon.png", 64, 64))
        .await
        .assert_forbidden();

    Ok(())
}

#[laravel::test]
async fn deleting_a_server_deletes_its_icon(app: Application) -> laravel::Result<()> {
    let disk = storage::fake("local")?;
    let setup = setup().await?;
    let _http = client::fake().with("*/api/servers/*", 204);
    app.post(url(&setup.server, "/icon"))
        .acting_as(&setup.owner)
        .attach("icon", Attachment::fake_image("icon.png", 64, 64))
        .await
        .assert_ok();

    let server = Server::find_or_fail(setup.server.id).await?;
    let file = server.icon.clone().unwrap();
    disk.assert_exists(&format!("server-icons/{file}")).await;

    app::servers::delete(server, false).await?;

    disk.assert_missing(&format!("server-icons/{file}")).await;

    Ok(())
}

#[laravel::test]
async fn allocations_are_taken_changed_and_given_back(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let primary = setup.server.allocation_id;
    // Same IP and node: can be taken. Other IP: can't.
    let free = create!(Allocation::factory() {
        node: &setup.node,
        ip: "0.0.0.0".parse::<std::net::IpAddr>().unwrap(),
        port: 25566,
    })
    .await?;
    create!(Allocation::factory() { node: &setup.node, port: 25567 }).await?;
    let path = url(&setup.server, "/allocations");

    let taken = app.post(&path).acting_as(&setup.owner).await.assert_created().json();
    assert_eq!(taken["id"], free.id);
    assert_eq!(taken["is_default"], false);
    // The limit is 2.
    app.post(&path).acting_as(&setup.owner).await.assert_status(409);

    let list = app
        .patch(format!("{path}/{}", free.id))
        .acting_as(&setup.owner)
        .json(json!({ "notes": "query port", "primary": true }))
        .await
        .assert_ok()
        .json();
    assert_eq!(list[0]["id"], free.id);
    assert_eq!(list[0]["is_default"], true);
    assert_eq!(list[0]["notes"], "query port");

    app.delete(format!("{path}/{}", free.id))
        .acting_as(&setup.owner)
        .await
        .assert_status(409);
    app.delete(format!("{path}/{primary}"))
        .acting_as(&setup.owner)
        .await
        .assert_no_content();
    assert_eq!(Allocation::find_or_fail(primary).await?.server_id, None);

    let other = Allocation::factory().create().await?;
    app.delete(format!("{path}/{}", other.id))
        .acting_as(&setup.owner)
        .await
        .assert_invalid_messages(&[("allocation", "This allocation isn't the server's.")]);

    Ok(())
}

#[laravel::test]
async fn managed_login_is_private_and_applies_on_boot(app: Application) -> laravel::Result<()> {
    let Setup { owner, mut server, .. } = setup().await?;
    let mut egg = Egg::find_or_fail(server.egg_id).await?;
    let path = url(&server, "/connection/password");
    app.post(&path).acting_as(&owner).await.assert_not_found();
    update!(egg {
        kind: app::models::EggKind::Database,
        features: Json(vec!["managed_postgres".to_string(), "eula".to_string()])
    })
    .await?;
    update!(server {
        database_password: "initial"
    })
    .await?;
    let helper = User::factory().create().await?;
    create!(Subuser {
        user_id: helper.id,
        server_id: server.id,
        permissions: Json(vec![Permission::WebsocketConnect])
    })
    .await?;
    app.post(&path).acting_as(&helper).await.assert_forbidden();
    app.put(&path).acting_as(&helper).await.assert_forbidden();
    app.get(url(&server, ""))
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_json_path("kind", json!("database"))
        .assert_json_path("engine", json!("postgresql"))
        .assert_json_path("egg_icon", json!("postgresql"))
        .assert_json_path(
            "capabilities",
            json!([
                "users",
                "backups",
                "schedules",
                "network",
                "activity",
                "settings",
                "connection_info"
            ]),
        );
    app.get(url(&server, "/players"))
        .acting_as(&owner)
        .await
        .assert_not_found();
    let info = app.get(url(&server, "/connection")).acting_as(&owner).await;
    info.assert_ok()
        .assert_json_path("host", json!("node.example.com"))
        .assert_json_path("username", json!("app"));
    assert!(info.json().get("password").is_none());
    app.post(&path)
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_json_path("password", json!("initial"));
    let _http = client::fake().with(
        "*/api/servers/*",
        json!({"state":"offline","is_suspended":false,"utilization":{}}),
    );
    let rotated = app.put(&path).acting_as(&owner).await;
    rotated.assert_ok();
    let password = rotated.json()["password"].clone();
    assert_eq!(password.as_str().unwrap().len(), 32);
    let server = Server::find_or_fail(server.id).await?;
    let raw = app::wings::server::load(vec![server]).await?;
    assert_eq!(raw[0].settings["environment"]["P_DATABASE_PASSWORD"], password);

    // The refused attempts above aren't here, and neither is any password.
    let logs = ActivityLog::query().order_by(ActivityLog::id).get().await?;
    let events: Vec<&str> = logs.iter().map(|log| log.event.as_str()).collect();
    assert_eq!(
        events,
        ["server:connection.reveal-password", "server:connection.rotate-password"]
    );
    let logged = serde_json::to_string(&logs)?;
    assert!(!logged.contains("initial") && !logged.contains(password.as_str().unwrap()));
    Ok(())
}

#[laravel::test]
async fn a_running_server_keeps_its_password(app: Application) -> laravel::Result<()> {
    let Setup { owner, mut server, .. } = setup().await?;
    let mut egg = Egg::find_or_fail(server.egg_id).await?;
    update!(egg {
        kind: app::models::EggKind::Database,
        features: Json(vec!["managed_postgres".to_string()])
    })
    .await?;
    update!(server {
        database_password: "initial"
    })
    .await?;
    let _http = client::fake().with(
        "*/api/servers/*",
        json!({"state":"running","is_suspended":false,"utilization":{}}),
    );
    let path = url(&server, "/connection/password");
    app.put(&path).acting_as(&owner).await.assert_status(409);
    app.post(&path)
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_json_path("password", json!("initial"));
    Ok(())
}

#[laravel::test]
async fn database_limits_apply_even_to_the_owner_and_wings(app: Application) -> laravel::Result<()> {
    let Setup { owner, server, node } = setup().await?;
    let mut egg = Egg::find_or_fail(server.egg_id).await?;
    update!(egg {
        kind: app::models::EggKind::Database,
        icon: Some(EggIcon::Redis)
    })
    .await?;
    app.get(url(&server, ""))
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_json_path("engine", json!(null))
        .assert_json_path("egg_icon", json!("redis"));
    app.get(url(&server, "/connection"))
        .acting_as(&owner)
        .await
        .assert_not_found();
    for path in ["/files/list?directory=/", "/startup", "/databases"] {
        app.get(url(&server, path)).acting_as(&owner).await.assert_forbidden();
    }
    app.post(url(&server, "/command"))
        .acting_as(&owner)
        .json(json!({"command":"test"}))
        .await
        .assert_forbidden();
    let ws = app.get(url(&server, "/websocket")).acting_as(&owner).await;
    ws.assert_ok();
    let permissions = claims(ws.json()["token"].as_str().unwrap(), &node).permissions;
    assert!(permissions.iter().any(|key| key == "websocket.connect"));
    assert!(permissions.iter().any(|key| key == "control.start"));
    assert!(!permissions.iter().any(|key| key == "*" || key == "control.console"));
    Ok(())
}

#[laravel::test]
async fn managed_engines_use_their_own_logins_and_reject_ambiguous_eggs(app: Application) -> laravel::Result<()> {
    let Setup { owner, mut server, .. } = setup().await?;
    let mut egg = Egg::find_or_fail(server.egg_id).await?;
    update!(server {
        database_password: "managed-test"
    })
    .await?;
    for (engine, username, database) in [("mariadb", "app", "app"), ("redis", "default", "0")] {
        update!(egg {
            kind: app::models::EggKind::Database,
            features: Json(vec![format!("managed_{engine}")])
        })
        .await?;
        app.get(url(&server, ""))
            .acting_as(&owner)
            .await
            .assert_ok()
            .assert_json_path("engine", json!(engine))
            .assert_json_path("egg_icon", json!(engine));
        app.get(url(&server, "/connection"))
            .acting_as(&owner)
            .await
            .assert_ok()
            .assert_json_path("username", json!(username))
            .assert_json_path("database", json!(database));
        let raw = app::wings::server::load(vec![server.clone()]).await?;
        assert_eq!(raw[0].settings["environment"]["P_DATABASE_PASSWORD"], "managed-test");
    }
    update!(egg {
        features: Json(vec!["managed_redis".to_string(), "managed_mariadb".to_string()])
    })
    .await?;
    app.get(url(&server, "/connection"))
        .acting_as(&owner)
        .await
        .assert_not_found();
    let raw = app::wings::server::load(vec![server]).await?;
    assert!(raw[0].settings["environment"].get("P_DATABASE_PASSWORD").is_none());
    Ok(())
}
