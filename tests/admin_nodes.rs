use app::models::{Allocation, Location, Node, Server, User};
use laravel::db;
use laravel::http::Method;
use laravel::http::client;
use laravel::model::create;
use laravel::testing::prelude::*;

fn node_input(location: &Location) -> serde_json::Value {
    json!({
        "name": "Node 1",
        "description": null,
        "location_id": location.id,
        "public": true,
        "fqdn": "Node1.Example.com",
        "scheme": "https",
        "behind_proxy": false,
        "maintenance_mode": false,
        "memory": 16384,
        "memory_overallocate": 0,
        "disk": 102400,
        "disk_overallocate": -1,
        "upload_size": 100,
        "daemon_listen": 8080,
        "daemon_sftp": 2022,
        "daemon_base": "/var/lib/pterodactyl/volumes",
    })
}

fn with(mut input: serde_json::Value, changes: serde_json::Value) -> serde_json::Value {
    for (key, value) in changes.as_object().unwrap() {
        input[key] = value.clone();
    }
    input
}

#[laravel::test]
async fn admins_can_create_nodes(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let location = Location::factory().create().await?;

    let created = app
        .post("/api/v1/admin/nodes")
        .acting_as(&admin)
        .json(node_input(&location))
        .await;
    created
        .assert_created()
        .assert_json_path("fqdn", json!("node1.example.com"))
        .assert_json_path("location.short", json!(&location.short))
        .assert_json_missing_path("daemon_token")
        .assert_json_missing_path("daemon_token_id");

    let node = Node::query().first_or_fail().await?;
    assert_eq!(node.daemon_token_id.len(), 16);
    assert_eq!(node.daemon_token.len(), 64);
    let stored: String = db::table("nodes").value("daemon_token").await?.unwrap();
    assert_ne!(stored, node.daemon_token.as_str(), "the token is stored encrypted");

    Ok(())
}

#[laravel::test]
async fn node_addresses_are_checked(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let location = Location::factory().create().await?;

    for (fqdn, scheme, behind_proxy) in [
        ("https://node1.example.com", "https", false),
        ("node1.example.com:8080", "https", false),
        ("10.0.0.5", "https", false),
    ] {
        app.post("/api/v1/admin/nodes")
            .acting_as(&admin)
            .json(with(
                node_input(&location),
                json!({ "fqdn": fqdn, "scheme": scheme, "behind_proxy": behind_proxy }),
            ))
            .await
            .assert_invalid(&["fqdn"]);
    }

    // An IP works over plain HTTP, or behind a proxy that holds the certificate.
    for (scheme, behind_proxy) in [("http", false), ("https", true)] {
        app.post("/api/v1/admin/nodes")
            .acting_as(&admin)
            .json(with(
                node_input(&location),
                json!({ "fqdn": "10.0.0.5", "scheme": scheme, "behind_proxy": behind_proxy }),
            ))
            .await
            .assert_created();
    }

    app.post("/api/v1/admin/nodes")
        .acting_as(&admin)
        .json(with(
            node_input(&location),
            json!({ "name": "bad/name", "location_id": 999, "memory": 0, "daemon_listen": 70000, "daemon_base": "relative/path", "scheme": "ftp" }),
        ))
        .await
        .assert_invalid(&["name", "location_id", "memory", "daemon_listen", "daemon_base", "scheme"]);

    Ok(())
}

#[laravel::test]
async fn nodes_can_be_listed_and_filtered(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let location = Location::factory().create().await?;
    Node::factory()
        .for_(Node::location, &location)
        .state(|node, _| node.name("alpha"))
        .create()
        .await?;
    Node::factory().state(|node, _| node.name("beta")).create().await?;

    app.get("/api/v1/admin/nodes")
        .acting_as(&admin)
        .await
        .assert_json_path("total", json!(2))
        .assert_json_path("data.0.name", json!("alpha"));

    app.get(format!("/api/v1/admin/nodes?location_id={}", location.id))
        .acting_as(&admin)
        .await
        .assert_json_path("total", json!(1));

    app.get("/api/v1/admin/nodes?search=bet")
        .acting_as(&admin)
        .await
        .assert_json_path("total", json!(1))
        .assert_json_path("data.0.name", json!("beta"));

    Ok(())
}

#[laravel::test]
async fn updating_a_node_sends_wings_its_new_settings(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let node = Node::factory().create().await?;
    let location = Location::find(node.location_id).await?.unwrap();
    let http = client::fake().with("*/api/update", 204);

    app.put(format!("/api/v1/admin/nodes/{}", node.id))
        .acting_as(&admin)
        .json(with(
            node_input(&location),
            json!({ "fqdn": &node.fqdn, "daemon_listen": 8443, "upload_size": 512 }),
        ))
        .await
        .assert_ok()
        .assert_json_path("wings_updated", json!(true))
        .assert_json_path("node.daemon_listen", json!(8443));

    // Wings still listens on the old port until it applies the change.
    let token = node.daemon_token.to_string();
    http.assert_sent(|request| {
        request.method() == Method::POST
            && request.url() == format!("https://{}:8080/api/update", node.fqdn)
            && request.has_header("authorization", &format!("Bearer {token}"))
            && request.data()["api"]["port"] == 8443
            && request.data()["api"]["upload_limit"] == 512
            && request.data()["token_id"] == node.daemon_token_id
    });

    Ok(())
}

#[laravel::test]
async fn updates_are_saved_when_wings_is_down(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let node = Node::factory().create().await?;
    let location = Location::find(node.location_id).await?.unwrap();
    let _http = client::fake().with("*", client::failed_connection());

    app.put(format!("/api/v1/admin/nodes/{}", node.id))
        .acting_as(&admin)
        .json(with(node_input(&location), json!({ "name": "Renamed" })))
        .await
        .assert_ok()
        .assert_json_path("wings_updated", json!(false));

    assert_eq!(Node::find(node.id).await?.unwrap().name, "Renamed");

    Ok(())
}

#[laravel::test]
async fn resetting_the_token_sends_the_new_one_with_the_old_one(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let node = Node::factory().create().await?;
    let http = client::fake().with("*/api/update", 204);

    app.put(format!("/api/v1/admin/nodes/{}/token", node.id))
        .acting_as(&admin)
        .await
        .assert_ok()
        .assert_json_path("wings_updated", json!(true));

    let fresh = Node::find(node.id).await?.unwrap();
    assert_ne!(fresh.daemon_token_id, node.daemon_token_id);
    assert_ne!(fresh.daemon_token.as_str(), node.daemon_token.as_str());

    let old = node.daemon_token.to_string();
    http.assert_sent(|request| {
        request.has_header("authorization", &format!("Bearer {old}"))
            && request.data()["token_id"] == fresh.daemon_token_id
            && request.data()["token"] == fresh.daemon_token.as_str()
    });

    Ok(())
}

#[laravel::test]
async fn the_configuration_holds_the_token_and_needs_a_session(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let node = Node::factory().create().await?;

    let response = app
        .get(format!("/api/v1/admin/nodes/{}/configuration", node.id))
        .acting_as(&admin)
        .await;
    response.assert_ok();
    let yaml = response.json()["yaml"].as_str().unwrap().to_owned();
    assert!(yaml.contains(&format!("token_id: {}", node.daemon_token_id)));
    assert!(yaml.contains(&format!("token: {}", node.daemon_token.as_str())));
    assert!(yaml.contains(&format!("uuid: {}", node.uuid)));
    assert!(yaml.contains("remote: http://localhost"));
    assert!(yaml.contains(&format!("cert: /etc/letsencrypt/live/{}/fullchain.pem", node.fqdn)));

    let key = app
        .post("/api/v1/account/api-keys")
        .acting_as(&admin)
        .json(json!({ "description": "CI" }))
        .await;
    let token = key.json()["token"].as_str().unwrap().to_owned();
    for (method, path) in [("GET", "configuration"), ("PUT", "token")] {
        let url = format!("/api/v1/admin/nodes/{}/{path}", node.id);
        let request = if method == "GET" { app.get(url) } else { app.put(url) };
        request
            .header("authorization", format!("Bearer {token}"))
            .await
            .assert_forbidden();
    }

    Ok(())
}

#[laravel::test]
async fn system_information_comes_from_wings(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let up = Node::factory().create().await?;
    let down = Node::factory().create().await?;
    let _http = client::fake()
        .with(
            &format!("{}:8080/api/system", up.fqdn),
            json!({ "architecture": "amd64", "cpu_count": 8, "kernel_version": "6.8.0", "os": "linux", "version": "1.11.0" }),
        )
        .with("*", client::failed_connection());

    app.get(format!("/api/v1/admin/nodes/{}/system-information", up.id))
        .acting_as(&admin)
        .await
        .assert_ok()
        .assert_json_path("version", json!("1.11.0"))
        .assert_json_path("cpu_count", json!(8));

    app.get(format!("/api/v1/admin/nodes/{}/system-information", down.id))
        .acting_as(&admin)
        .await
        .assert_status(502);

    Ok(())
}

#[laravel::test]
async fn admins_can_delete_nodes(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let node = Node::factory().create().await?;

    app.delete(format!("/api/v1/admin/nodes/{}", node.id))
        .acting_as(&admin)
        .await
        .assert_no_content();
    assert_eq!(Node::query().count().await?, 0);

    Ok(())
}

#[laravel::test]
async fn nodes_show_whether_they_answer(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let up = create!(Node::factory() { fqdn: "up.example.com" }).await?;
    let down = create!(Node::factory() { fqdn: "down.example.com" }).await?;
    // Something else is listening there, or the token is wrong.
    let refusing = create!(Node::factory() { fqdn: "refusing.example.com" }).await?;
    let _http = client::fake()
        .with("*down.example.com*", client::failed_connection())
        .with("*refusing.example.com*", 403)
        .with(
            "*up.example.com*",
            json!({ "architecture": "amd64", "cpu_count": 8, "kernel_version": "6", "os": "linux", "version": "1.11" }),
        );

    let statuses = app
        .get("/api/v1/admin/nodes/status")
        .acting_as(&admin)
        .await
        .assert_ok()
        .json();

    assert_eq!(
        statuses,
        json!([
            { "id": up.id, "online": true },
            { "id": down.id, "online": false },
            { "id": refusing.id, "online": false },
        ])
    );

    Ok(())
}

#[laravel::test]
async fn a_nodes_servers_show_what_they_use(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let node = create!(Node::factory() { fqdn: "node.example.com" }).await?;
    let allocation = create!(Allocation::factory() { node: &node }).await?;
    let known = create!(Server::factory() { name: "A", node: &node, allocation: &allocation }).await?;
    let allocation = create!(Allocation::factory() { node: &node }).await?;
    create!(Server::factory() { name: "B", node: &node, allocation: &allocation }).await?;
    // On another node.
    Server::factory().create().await?;
    let url = format!("/api/v1/admin/nodes/{}/servers", node.id);

    {
        let _http = client::fake().with(
            "*/api/servers",
            json!([{
                "state": "running", "is_suspended": false,
                "utilization": { "cpu_absolute": 12.5, "memory_bytes": 1000, "disk_bytes": 2000 },
                "configuration": { "uuid": known.uuid.to_string() },
            }]),
        );
        let servers = app.get(&url).acting_as(&admin).await.assert_ok().json();
        assert_eq!(servers.as_array().unwrap().len(), 2);
        assert_eq!(servers[0]["state"], "running");
        assert_eq!(servers[0]["cpu"], 12.5);
        assert_eq!(servers[0]["memory"], 1000);
        assert_eq!(servers[0]["disk"], 2000);
        assert_eq!(servers[1]["state"], json!(null));
    }

    let _http = client::fake().with("*", client::failed_connection());
    app.get(&url).acting_as(&admin).await.assert_status(502);

    Ok(())
}
