use app::models::{Egg, EggVariable, Tag, User};
use laravel::testing::prelude::*;

fn fixture(name: &str) -> serde_json::Value {
    let path = format!("{}/tests/fixtures/eggs/{name}.json", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

async fn import(app: &Application, admin: &User, file: serde_json::Value) -> serde_json::Value {
    let response = app.post("/api/v1/admin/eggs/import").acting_as(admin).json(file).await;
    response.assert_created();
    response.json()
}

fn egg_input() -> serde_json::Value {
    json!({
        "name": "Custom",
        "author": "admin@example.com",
        "description": null,
        "icon": null,
        "docker_images": [{ "name": "Debian", "image": "ghcr.io/parkervcp/yolks:debian" }],
        "startup": "./run.sh",
        "features": [],
        "file_denylist": [],
        "update_url": null,
        "config_files": {},
        "config_startup": { "done": "ready" },
        "config_logs": {},
        "config_stop": "^C",
        "script_install": "#!/bin/bash\necho hi",
        "script_container": "debian:bookworm-slim",
        "script_entry": "bash",
        "script_is_privileged": true,
        "force_outgoing_ip": false,
        "tag_ids": [],
    })
}

#[laravel::test]
async fn a_ptdl_v2_egg_imports(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;

    let egg = import(&app, &admin, fixture("paper")).await;

    assert_eq!(egg["name"], "Paper");
    // The file's image order is kept: the first one is the default.
    assert_eq!(
        egg["docker_images"][0],
        json!({ "name": "Java 25", "image": "ghcr.io/pterodactyl/yolks:java_25" })
    );
    assert_eq!(egg["docker_images"].as_array().unwrap().len(), 6);
    assert_eq!(egg["config_startup"]["done"], ")! For help, type ");
    assert_eq!(egg["config_files"]["server.properties"]["parser"], "properties");
    assert_eq!(egg["config_stop"], "stop");
    assert_eq!(egg["features"], json!(["eula", "java_version", "pid_limit"]));
    let names: Vec<&str> = egg["variables"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["env_variable"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        ["MINECRAFT_VERSION", "SERVER_JARFILE", "DL_PATH", "BUILD_NUMBER"]
    );
    assert_eq!(egg["variables"][0]["rules"], "nullable|string|max:20");

    Ok(())
}

#[laravel::test]
async fn a_ptdl_v1_egg_imports(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;

    let egg = import(&app, &admin, fixture("garrys-mod")).await;

    assert_eq!(
        egg["docker_images"],
        json!([{ "name": "ghcr.io/pterodactyl/games:source", "image": "ghcr.io/pterodactyl/games:source" }])
    );
    assert_eq!(egg["variables"].as_array().unwrap().len(), 8);
    assert_eq!(EggVariable::query().count().await?, 8);

    Ok(())
}

#[laravel::test]
async fn broken_egg_files_are_refused(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let mut reserved = fixture("paper");
    reserved["variables"][0]["env_variable"] = json!("SERVER_PORT");
    let mut twice = fixture("paper");
    twice["variables"][1]["env_variable"] = json!("MINECRAFT_VERSION");
    let mut version = fixture("paper");
    version["meta"]["version"] = json!("PTDL_v9");
    let mut config = fixture("paper");
    config["config"]["files"] = json!("{ not json");

    for (file, message) in [
        (json!({ "hello": "world" }), "valid egg file"),
        (reserved, "set by the panel"),
        (twice, "defined twice"),
        (version, "PTDL_v9"),
        (config, "config.files"),
    ] {
        app.post("/api/v1/admin/eggs/import")
            .acting_as(&admin)
            .json(file)
            .await
            .assert_invalid_messages(&[("file", message)]);
    }
    assert_eq!(Egg::query().count().await?, 0);

    Ok(())
}

#[laravel::test]
async fn re_importing_keeps_matching_variables(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let mut file = fixture("paper");
    file["tags"] = json!(["minecraft", "java"]);
    let egg = import(&app, &admin, file.clone()).await;
    let id = egg["id"].as_u64().unwrap();
    let jarfile = egg["variables"][1]["id"].clone();
    assert_eq!(Tag::query().count().await?, 2);

    // A newer version of the file drops DL_PATH, adds EULA and changes the startup command.
    let variables = file["variables"].as_array_mut().unwrap();
    variables.retain(|variable| variable["env_variable"] != "DL_PATH");
    variables.push(json!({
        "name": "EULA", "description": "", "env_variable": "EULA", "default_value": "true",
        "user_viewable": true, "user_editable": false, "rules": "required|boolean"
    }));
    file["startup"] = json!("java -jar server.jar");
    file["tags"] = json!(["minecraft"]);

    let response = app
        .put(format!("/api/v1/admin/eggs/{id}/import"))
        .acting_as(&admin)
        .json(file)
        .await;
    response.assert_ok();
    let updated = response.json();

    assert_eq!(updated["startup"], "java -jar server.jar");
    assert_eq!(
        updated["variables"][1]["id"], jarfile,
        "servers keep their value for a variable the file still has"
    );
    let names: Vec<&str> = updated["variables"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["env_variable"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["MINECRAFT_VERSION", "SERVER_JARFILE", "BUILD_NUMBER", "EULA"]);
    assert_eq!(updated["tags"].as_array().unwrap().len(), 1);
    assert_eq!(updated["tags"][0]["slug"], "minecraft");

    Ok(())
}

#[laravel::test]
async fn an_exported_egg_imports_the_same(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let mut file = fixture("paper");
    file["tags"] = json!(["minecraft"]);
    let original = import(&app, &admin, file).await;

    let export = app
        .get(format!("/api/v1/admin/eggs/{}/export", original["id"]))
        .acting_as(&admin)
        .await;
    export
        .assert_ok()
        .assert_json_path("meta.version", json!("PTDL_v2"))
        .assert_json_path("tags", json!(["minecraft"]));
    // Configuration is written as JSON inside strings, as every panel expects.
    assert!(export.json()["config"]["files"].is_string());

    let copy = import(&app, &admin, export.json()).await;
    for field in [
        "name",
        "author",
        "docker_images",
        "startup",
        "config_files",
        "config_startup",
        "config_stop",
        "script_install",
        "features",
    ] {
        assert_eq!(copy[field], original[field], "{field} survives the round trip");
    }
    assert_eq!(copy["variables"].as_array().unwrap().len(), 4);

    Ok(())
}

#[laravel::test]
async fn admins_can_create_and_edit_eggs(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let tag = Tag::factory().create().await?;

    let created = app
        .post("/api/v1/admin/eggs")
        .acting_as(&admin)
        .json({
            let mut input = egg_input();
            input["tag_ids"] = json!([tag.id]);
            input
        })
        .await;
    created
        .assert_created()
        .assert_json_path("tags.0.slug", json!(&tag.slug))
        .assert_json_path("kind", json!("game"))
        .assert_json_path("icon", json!(null));
    let id = created.json()["id"].as_u64().unwrap();

    let mut input = egg_input();
    input["name"] = json!("Renamed");
    input["kind"] = json!("database");
    input["icon"] = json!("cs2");
    app.put(format!("/api/v1/admin/eggs/{id}"))
        .acting_as(&admin)
        .json(input)
        .await
        .assert_ok()
        .assert_json_path("kind", json!("database"))
        .assert_json_path("name", json!("Renamed"))
        .assert_json_path("icon", json!("cs2"))
        .assert_json_path("tags", json!([]));
    app.get("/api/v1/admin/eggs")
        .acting_as(&admin)
        .await
        .assert_json_path("data.0.icon", json!("cs2"));

    let mut unknown_icon = egg_input();
    unknown_icon["icon"] = json!("doom");
    app.put(format!("/api/v1/admin/eggs/{id}"))
        .acting_as(&admin)
        .json(unknown_icon)
        .await
        .assert_invalid(&["icon"]);

    let mut bad = egg_input();
    bad["docker_images"] = json!([]);
    bad["config_startup"] = json!("done");
    app.post("/api/v1/admin/eggs")
        .acting_as(&admin)
        .json(bad)
        .await
        .assert_status(422);
    let mut bad_image = egg_input();
    bad_image["docker_images"] = json!([{ "name": "Bad", "image": "rm -rf /" }]);
    app.post("/api/v1/admin/eggs")
        .acting_as(&admin)
        .json(bad_image)
        .await
        .assert_invalid(&["docker_images.0.image"]);

    app.delete(format!("/api/v1/admin/eggs/{id}"))
        .acting_as(&admin)
        .await
        .assert_no_content();
    assert_eq!(Egg::query().count().await?, 0);

    Ok(())
}

#[laravel::test]
async fn eggs_can_be_listed_by_tag(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let mut file = fixture("paper");
    file["tags"] = json!(["minecraft"]);
    import(&app, &admin, file).await;
    import(&app, &admin, fixture("garrys-mod")).await;

    app.get("/api/v1/admin/eggs")
        .acting_as(&admin)
        .await
        .assert_json_path("total", json!(2));
    app.get("/api/v1/admin/eggs?tag=minecraft")
        .acting_as(&admin)
        .await
        .assert_json_path("total", json!(1))
        .assert_json_path("data.0.name", json!("Paper"));
    app.get("/api/v1/admin/eggs?search=garry")
        .acting_as(&admin)
        .await
        .assert_json_path("total", json!(1));

    Ok(())
}

#[laravel::test]
async fn variables_can_be_managed_and_reordered(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let egg = import(&app, &admin, fixture("paper")).await;
    let id = egg["id"].as_u64().unwrap();
    let url = format!("/api/v1/admin/eggs/{id}/variables");
    let variable = |env: &str| {
        json!({
            "name": "Max players", "description": null, "env_variable": env, "default_value": "20",
            "user_viewable": true, "user_editable": true, "rules": "required|integer|between:1,500"
        })
    };

    let created = app.post(&url).acting_as(&admin).json(variable("MAX_PLAYERS")).await;
    created.assert_created().assert_json_path("sort_order", json!(4));
    let new_id = created.json()["id"].as_u64().unwrap();

    app.post(&url)
        .acting_as(&admin)
        .json(variable("MAX_PLAYERS"))
        .await
        .assert_invalid(&["env_variable"]);
    app.post(&url)
        .acting_as(&admin)
        .json(variable("SERVER_MEMORY"))
        .await
        .assert_invalid(&["env_variable"]);
    app.post(&url)
        .acting_as(&admin)
        .json(variable("1BAD-NAME"))
        .await
        .assert_invalid(&["env_variable"]);

    app.put(format!("{url}/{new_id}"))
        .acting_as(&admin)
        .json(variable("PLAYERS"))
        .await
        .assert_ok()
        .assert_json_path("env_variable", json!("PLAYERS"));

    // Reordering needs every variable exactly once.
    let mut ids: Vec<u64> = egg["variables"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["id"].as_u64().unwrap())
        .collect();
    app.put(format!("{url}/order"))
        .acting_as(&admin)
        .json(json!({ "ids": ids }))
        .await
        .assert_invalid(&["ids"]);
    ids.insert(0, new_id);
    app.put(format!("{url}/order"))
        .acting_as(&admin)
        .json(json!({ "ids": ids }))
        .await
        .assert_ok()
        .assert_json_path("0.env_variable", json!("PLAYERS"))
        .assert_json_path("4.env_variable", json!("BUILD_NUMBER"));

    // A variable is only reachable through its own egg.
    let other = import(&app, &admin, fixture("garrys-mod")).await;
    app.delete(format!("/api/v1/admin/eggs/{}/variables/{new_id}", other["id"]))
        .acting_as(&admin)
        .await
        .assert_not_found();
    app.delete(format!("{url}/{new_id}"))
        .acting_as(&admin)
        .await
        .assert_no_content();

    Ok(())
}

#[laravel::test]
async fn admins_can_manage_tags(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let mut file = fixture("paper");
    file["tags"] = json!(["minecraft"]);
    import(&app, &admin, file).await;

    let created = app
        .post("/api/v1/admin/tags")
        .acting_as(&admin)
        .json(json!({ "name": "Source Engine!", "color": "#f97316" }))
        .await;
    created
        .assert_created()
        .assert_json_path("slug", json!("source-engine"));
    let id = created.json()["id"].as_u64().unwrap();

    app.post("/api/v1/admin/tags")
        .acting_as(&admin)
        .json(json!({ "name": "source engine" }))
        .await
        .assert_invalid(&["name"]);
    app.post("/api/v1/admin/tags")
        .acting_as(&admin)
        .json(json!({ "name": "Bad color", "color": "red; background: url(x)" }))
        .await
        .assert_invalid(&["color"]);

    app.get("/api/v1/admin/tags")
        .acting_as(&admin)
        .await
        .assert_json_path("0.slug", json!("minecraft"))
        .assert_json_path("0.eggs_count", json!(1));

    let minecraft = Tag::first_where(Tag::slug.eq("minecraft")).await?.unwrap();
    app.put(format!("/api/v1/admin/tags/{id}"))
        .acting_as(&admin)
        .json(json!({ "name": "Minecraft" }))
        .await
        .assert_invalid(&["name"]);

    app.delete(format!("/api/v1/admin/tags/{}", minecraft.id))
        .acting_as(&admin)
        .await
        .assert_no_content();
    assert_eq!(Egg::query().count().await?, 1, "deleting a tag keeps its eggs");

    Ok(())
}

#[laravel::test]
async fn managed_postgres_template_imports_as_database(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let file: serde_json::Value = serde_json::from_str(include_str!("../eggs/managed-postgres-17.json")).unwrap();
    app.post("/api/v1/admin/eggs/import")
        .acting_as(&admin)
        .json(file)
        .await
        .assert_created()
        .assert_json_path("kind", json!("database"));
    let mut input = egg_input();
    input["kind"] = json!("database");
    app.post("/api/v1/admin/eggs")
        .acting_as(&admin)
        .json(input)
        .await
        .assert_created()
        .assert_json_path("kind", json!("database"));
    Ok(())
}
