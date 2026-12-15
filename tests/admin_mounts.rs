use app::models::{Egg, Mount, Node, User, normalize_path};
use laravel::testing::prelude::*;

#[test]
fn paths_are_normalized() {
    assert_eq!(normalize_path("/mnt//maps/./x/../"), Some("/mnt/maps".into()));
    assert_eq!(normalize_path("/"), Some("/".into()));
    assert_eq!(normalize_path("mnt/maps"), None);
    assert_eq!(normalize_path("/../etc"), None);
}

#[test]
fn dangerous_sources_and_targets_are_refused() {
    assert_eq!(Mount::check_source("/mnt/maps/").as_deref(), Ok("/mnt/maps"));
    // Wings' token, or anything that contains it.
    for source in [
        "/etc/pterodactyl",
        "/etc/pterodactyl/config.yml",
        "/etc",
        "/",
        "/mnt/../etc/pterodactyl",
    ] {
        assert!(Mount::check_source(source).is_err(), "{source}");
    }
    // Every server's files at once, but one server's may be shared.
    for source in ["/var/lib/pterodactyl/volumes", "/var/lib", "/var"] {
        assert!(Mount::check_source(source).is_err(), "{source}");
    }
    assert!(Mount::check_source("/var/lib/pterodactyl/volumes/0b8f/maps").is_ok());

    assert!(Mount::check_target("/home/container/maps").is_ok());
    for target in ["/home/container", "/home", "/", "relative"] {
        assert!(Mount::check_target(target).is_err(), "{target}");
    }
}

fn input(name: &str) -> serde_json::Value {
    json!({
        "name": name,
        "description": null,
        "source": "/mnt/maps/",
        "target": "/home/container/maps",
        "read_only": true,
        "user_mountable": false,
    })
}

#[laravel::test]
async fn admins_can_manage_mounts(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;

    let created = app
        .post("/api/v1/admin/mounts")
        .acting_as(&admin)
        .json(input("Maps"))
        .await;
    created
        .assert_created()
        .assert_json_path("source", json!("/mnt/maps"))
        .assert_json_path("read_only", json!(true))
        .assert_json_path("eggs", json!([]));
    let id = created.json()["id"].as_u64().unwrap();

    app.post("/api/v1/admin/mounts")
        .acting_as(&admin)
        .json(input("Maps"))
        .await
        .assert_invalid(&["name"]);
    app.post("/api/v1/admin/mounts")
        .acting_as(&admin)
        .json({
            let mut bad = input("Etc");
            bad["source"] = json!("/etc");
            bad["target"] = json!("/home");
            bad
        })
        .await
        .assert_invalid(&["source"]);

    let mut renamed = input("World maps");
    renamed["read_only"] = json!(false);
    app.put(format!("/api/v1/admin/mounts/{id}"))
        .acting_as(&admin)
        .json(renamed)
        .await
        .assert_ok()
        .assert_json_path("name", json!("World maps"))
        .assert_json_path("read_only", json!(false));

    app.get("/api/v1/admin/mounts?search=world")
        .acting_as(&admin)
        .await
        .assert_json_path("total", json!(1))
        .assert_json_path("data.0.nodes_count", json!(0));

    app.delete(format!("/api/v1/admin/mounts/{id}"))
        .acting_as(&admin)
        .await
        .assert_no_content();
    assert_eq!(Mount::query().count().await?, 0);

    Ok(())
}

#[laravel::test]
async fn mounts_are_linked_to_eggs_and_nodes(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let mount = Mount::factory().create().await?;
    let eggs = Egg::factory().count(2).create().await?;
    let node = Node::factory().create().await?;

    let linked = app
        .put(format!("/api/v1/admin/mounts/{}/eggs", mount.id))
        .acting_as(&admin)
        .json(json!({ "ids": [eggs[0].id, eggs[1].id] }))
        .await;
    linked.assert_ok();
    assert_eq!(linked.json()["eggs"].as_array().unwrap().len(), 2);

    app.put(format!("/api/v1/admin/mounts/{}/eggs", mount.id))
        .acting_as(&admin)
        .json(json!({ "ids": [eggs[1].id] }))
        .await
        .assert_ok()
        .assert_json_path("eggs", json!([{ "id": eggs[1].id, "name": &eggs[1].name }]));

    app.put(format!("/api/v1/admin/mounts/{}/nodes", mount.id))
        .acting_as(&admin)
        .json(json!({ "ids": [node.id, 9999] }))
        .await
        .assert_invalid(&["ids.1"]);

    app.put(format!("/api/v1/admin/mounts/{}/nodes", mount.id))
        .acting_as(&admin)
        .json(json!({ "ids": [node.id] }))
        .await
        .assert_ok()
        .assert_json_path("nodes.0.name", json!(&node.name));

    // The node's Wings now allows the mount's source.
    let response = app
        .get(format!("/api/v1/admin/nodes/{}/configuration", node.id))
        .acting_as(&admin)
        .await;
    let yaml = response.json()["yaml"].as_str().unwrap().to_owned();
    assert!(yaml.contains(&format!("allowed_mounts:\n- {}", mount.source)), "{yaml}");

    Ok(())
}
