use app::addons::{AddonFolder, AddonLoader, AddonProvider};
use app::alerts::{self, AlertSettings};
use app::mail::{AlertEmail, Branded};
use app::models::{Allocation, Egg, Node, Server, ServerAddon, ServerModpack, Subuser, User};
use app::modpacks::ModpackProvider;
use app::modpacks::script::Keep;
use app::permissions::Permission;
use app::updates;
use laravel::db::Json;
use laravel::http::client::{self, Request};
use laravel::mail;
use laravel::model::create;
use laravel::str::Uuid;
use laravel::testing::prelude::*;

async fn server(owner: &User, name: &str) -> laravel::Result<Server> {
    let node = create!(Node::factory() { name: "Frankfurt", fqdn: "node.example.com" }).await?;
    let egg = create!(Egg::factory() { features: Json(vec!["eula".to_owned()]) }).await?;
    let allocation = create!(Allocation::factory() { node: &node }).await?;

    create!(Server::factory() { name: name, node: &node, egg: &egg, allocation: &allocation, owner: owner }).await
}

async fn plugin(server: &Server, project: &str, name: &str, version: &str) -> laravel::Result<ServerAddon> {
    create!(ServerAddon {
        server_id: server.id,
        provider: AddonProvider::Modrinth,
        project_id: project,
        version_id: version,
        version_name: version,
        name: name,
        page_url: "https://modrinth.com/project/x",
        folder: AddonFolder::Plugins,
        file: format!("{project}.jar"),
        loader: Some(AddonLoader::Paper),
        game_version: Some("1.20.1".to_owned()),
    })
    .await
}

async fn modpack(server: &Server) -> laravel::Result<ServerModpack> {
    create!(ServerModpack {
        server_id: server.id,
        install_id: Uuid::new_v4(),
        provider: ModpackProvider::Modrinth,
        project_id: "pack",
        version_id: "p1",
        version_name: "1.0",
        name: "A Pack",
        page_url: "https://modrinth.com/project/pack",
        game_version: "1.21.1",
        loader: AddonLoader::Fabric,
        loader_version: "0.16",
        missing: Json(Vec::new()),
        container: "x",
        script: "x",
        keep: Keep::Pack,
        previous_startup: "x",
        previous_image: "x",
    })
    .await
}

fn version(id: &str, game: &str, needs: &[&str]) -> serde_json::Value {
    json!({
        "id": id, "project_id": "x", "version_number": id, "name": id, "version_type": "release",
        "date_published": "2026-12-10T20:31:06.157914Z", "game_versions": [game], "loaders": ["paper"],
        "files": [{ "url": "https://cdn.modrinth.com/new.jar", "filename": "new.jar", "primary": true, "size": 1, "hashes": {} }],
        "dependencies": needs.iter()
            .map(|id| json!({ "project_id": id, "file_name": null, "dependency_type": "required" }))
            .collect::<Vec<_>>(),
    })
}

/// A Paper 1.21.1 server that has every plugin but `gone`.
fn files(request: &Request) -> client::FakeResponse {
    let entry = |name: &str, directory: bool| {
        json!({
            "name": name, "created": "x", "modified": "x", "mode": "x", "mode_bits": "644", "size": 1,
            "directory": directory, "file": !directory, "symlink": false, "mime": "x",
        })
    };
    let entries = if request.url().ends_with("directory=%2F") {
        vec![
            entry("version_history.json", false),
            entry("paper.yml", false),
            entry("plugins", true),
        ]
    } else {
        vec![
            entry("perms.jar", false),
            entry("same.jar", false),
            entry("down.jar", false),
        ]
    };
    client::response().json(json!(entries))
}

fn sites() -> client::HttpFake {
    client::fake()
        .with("*/files/list-directory*", files)
        .with(
            "*/files/contents*",
            r#"{"currentVersion":"1.21.1-69-abc (MC: 1.21.1)"}"#,
        )
        .with(
            "api.modrinth.com/v2/project/perms/version*",
            json!([version("v2", "1.21.1", &["lib", "same"]), version("v1", "1.21.1", &[])]),
        )
        .with(
            "api.modrinth.com/v2/project/same/version*",
            json!([version("v1", "1.21.1", &[])]),
        )
        .with(
            "api.modrinth.com/v2/project/gone/version*",
            json!([version("v2", "1.21.1", &[]), version("v1", "1.21.1", &[])]),
        )
        .with("api.modrinth.com/v2/project/down/version*", 500)
        .with(
            "api.modrinth.com/v2/project/pack/version*",
            json!([
                version("p3", "26.1", &[]),
                version("p2", "1.21.1", &[]),
                version("p1", "1.21.1", &[])
            ]),
        )
        .with(
            "api.modrinth.com/v2/projects*",
            json!([{ "id": "lib", "title": "Library", "description": "", "downloads": 1 }]),
        )
}

#[laravel::test]
async fn updates_are_found_and_kept(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let server = server(&owner, "Survival").await?;
    for (project, name) in [("perms", "Perms"), ("same", "Same"), ("gone", "Gone"), ("down", "Down")] {
        plugin(&server, project, name, "v1").await?;
    }
    modpack(&server).await?;
    let http = sites();

    let before = app.get("/api/v1/updates").acting_as(&owner).await.assert_ok().json();
    assert_eq!(before[0]["checked_at"], json!(null));
    assert_eq!(before[0]["addons"], json!([]));

    let checked = app
        .post(format!("/api/v1/servers/{}/updates/check", server.uuid))
        .acting_as(&owner)
        .await
        .assert_ok()
        .json();
    assert_eq!(checked["failed"], json!(["Down"]));

    let listed = app.get("/api/v1/updates").acting_as(&owner).await.assert_ok().json();
    let addons = listed[0]["addons"].as_array().unwrap();
    // The one whose file is gone isn't offered.
    assert_eq!(addons.len(), 1, "{addons:?}");
    assert_eq!(addons[0]["name"], "Perms");
    assert_eq!(addons[0]["latest_version_id"], "v2");
    assert_eq!(addons[0]["needs"], json!(["Library"]));
    // The files say it isn't on the version the plugin was installed for any more.
    assert_eq!(addons[0]["game_version"], "1.21.1");
    // Not the newest one, which is for another version of the game.
    assert_eq!(listed[0]["modpack"]["latest_version_id"], "p2");
    http.assert_sent(|request| request.url().contains("1.21.1"));

    Ok(())
}

#[laravel::test]
async fn only_servers_whose_files_you_may_see_are_listed(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let helper = User::factory().create().await?;
    for (name, permission) in [("Seen", Permission::FileRead), ("Hidden", Permission::BackupRead)] {
        let server = server(&owner, name).await?;
        plugin(&server, "perms", "Perms", "v1").await?;
        create!(Subuser {
            user_id: helper.id,
            server_id: server.id,
            permissions: Json(vec![permission])
        })
        .await?;
        let checked = app
            .post(format!("/api/v1/servers/{}/updates/check", server.uuid))
            .acting_as(&helper);
        if name == "Hidden" {
            checked.await.assert_forbidden();
        }
    }
    // Nothing on it that the panel installed.
    server(&owner, "Empty").await?;

    let names = async |user: &User| {
        let body = app.get("/api/v1/updates").acting_as(user).await.assert_ok().json();
        body.as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["server"]["name"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(names(&owner).await, ["Hidden", "Seen"]);
    assert_eq!(names(&helper).await, ["Seen"]);

    Ok(())
}

#[laravel::test]
async fn an_update_doesnt_bring_back_a_deleted_plugin(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let server = server(&owner, "Survival").await?;
    plugin(&server, "gone", "Gone", "v1").await?;
    plugin(&server, "perms", "Perms", "v1").await?;
    let project = |id: &str| json!({ "id": id, "slug": id, "title": id, "description": "", "downloads": 1, "updated": "2026-12-10T20:31:20Z" });
    let http = sites()
        .with("api.modrinth.com/v2/project/gone", project("gone"))
        .with("api.modrinth.com/v2/project/perms", project("perms"))
        .with("*/files/pull", 204)
        .with("*/files/delete", 204);
    let update = async |project: &str| {
        app.post(format!("/api/v1/servers/{}/addons", server.uuid))
            .acting_as(&owner)
            .json(json!({
                "provider": "modrinth", "project_id": project, "version_id": "v2", "loader": "paper",
                "game_version": "1.21.1", "only_update": true,
            }))
            .await
    };

    update("gone").await.assert_not_found();
    http.assert_not_sent(|request| request.url().ends_with("/files/pull"));
    update("perms").await.assert_created();
    http.assert_sent(|request| request.url().ends_with("/files/pull"));

    Ok(())
}

#[laravel::test]
async fn the_daily_check_emails_once_about_an_update(_app: Application) -> laravel::Result<()> {
    let mail = mail::fake();
    let (wants, doesnt) = (User::factory().create().await?, User::factory().create().await?);
    assert!(!doesnt.alert_settings().updates_available);
    let on = AlertSettings {
        updates_available: true,
        ..AlertSettings::default()
    };
    alerts::save_settings(&wants, on).await?;
    for owner in [&wants, &doesnt] {
        let server = server(owner, "Survival").await?;
        plugin(&server, "perms", "Perms", "v1").await?;
        modpack(&server).await?;
    }
    let _http = sites();

    updates::check_all().await?;
    updates::check_all().await?;

    let emails = mail.queued::<Branded<AlertEmail>>();
    assert_eq!(emails.len(), 1);
    assert!(emails[0].has_to(&wants.email));
    let email = &emails[0].mailable().mail;
    assert_eq!(email.subject, "2 updates are available");
    assert_eq!(email.lines[1], "Survival: A Pack, Perms");
    assert_eq!(email.url, "http://localhost:3000/updates");

    Ok(())
}
