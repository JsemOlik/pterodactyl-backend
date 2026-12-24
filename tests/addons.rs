use app::models::{ActivityLog, Allocation, Egg, Node, Server, ServerAddon, Subuser, User};
use app::permissions::Permission;
use app::settings::Settings;
use laravel::db::Json;
use laravel::http::Method;
use laravel::http::client::{self, Request};
use laravel::model::create;
use laravel::testing::prelude::*;

const JAR: &str = "https://cdn.modrinth.com/data/Vebnzrzj/versions/new/LuckPerms-5.5.jar";

async fn server_with(features: &[&str]) -> laravel::Result<(User, Server)> {
    let owner = User::factory().create().await?;
    let node = create!(Node::factory() { name: "Frankfurt", fqdn: "node.example.com" }).await?;
    let egg = create!(Egg::factory() {
        features: Json(features.iter().map(|feature| (*feature).to_owned()).collect::<Vec<_>>()),
    })
    .await?;
    let allocation = create!(Allocation::factory() { node: &node }).await?;
    let server = create!(Server::factory() { node: &node, egg: &egg, allocation: &allocation, owner: &owner }).await?;

    Ok((owner, server))
}

fn url(server: &Server, path: &str) -> String {
    format!("/api/v1/servers/{}/addons{path}", server.uuid)
}

fn entry(name: &str, directory: bool, modified: &str) -> serde_json::Value {
    json!({
        "name": name, "created": modified, "modified": modified, "mode": "-rw-r--r--", "mode_bits": "644",
        "size": 1200, "directory": directory, "file": !directory, "symlink": false, "mime": "application/jar",
    })
}

/// Wings' file listing: each folder's entries. Folders that aren't given fail with a 500, as Wings does.
fn listing(folders: &[(&str, &[(&str, bool)])]) -> impl Fn(&Request) -> client::FakeResponse + use<> {
    let folders: Vec<(String, serde_json::Value)> = folders
        .iter()
        .map(|(folder, entries)| {
            let entries: Vec<_> = entries
                .iter()
                .enumerate()
                .map(|(i, (name, directory))| entry(name, *directory, &format!("2026-12-{:02}T10:00:00Z", i + 1)))
                .collect();
            (format!("directory={}", folder.replace('/', "%2F")), json!(entries))
        })
        .collect();
    move |request| {
        folders
            .iter()
            .find(|(query, _)| request.url().ends_with(query))
            .map_or_else(
                || client::response().status(500).json(json!({ "error": "unexpected" })),
                |(_, entries)| client::response().json(entries.clone()),
            )
    }
}

fn project() -> serde_json::Value {
    json!({
        "id": "Vebnzrzj", "slug": "luckperms", "title": "LuckPerms", "description": "Permissions",
        "icon_url": "https://cdn.modrinth.com/icon.webp", "downloads": 10, "updated": "2026-12-10T20:31:20.626025+00:00",
    })
}

fn version(id: &str, kind: &str, file: &str, url: &str) -> serde_json::Value {
    json!({
        "id": id, "version_number": format!("v-{id}"), "version_type": kind,
        "date_published": "2026-12-10T20:31:06.157914Z", "game_versions": ["1.21.1"],
        "files": [
            { "url": "https://cdn.modrinth.com/sources.jar", "filename": "sources.jar", "primary": false, "size": 1 },
            { "url": url, "filename": file, "primary": true, "size": 1509558 },
        ],
        "dependencies": [
            { "project_id": "P7dR8mSH", "file_name": null, "dependency_type": "required" },
            { "project_id": "ignored", "file_name": null, "dependency_type": "optional" },
        ],
    })
}

async fn events() -> laravel::Result<Vec<String>> {
    Ok(ActivityLog::query()
        .order_by(ActivityLog::id)
        .get()
        .await?
        .into_iter()
        .map(|log| log.event)
        .collect())
}

#[laravel::test]
async fn the_servers_software_is_read_from_its_files(app: Application) -> laravel::Result<()> {
    let (owner, server) = server_with(&["eula"]).await?;
    let detected = async |folders: &[(&str, &[(&str, bool)])], history: &str| {
        let _http = client::fake()
            .with("*/files/list-directory*", listing(folders))
            .with("*/files/contents*", history)
            .with(
                "api.modrinth.com/v2/tag/game_version",
                json!([{ "version": "26.4-rc-1", "version_type": "snapshot" }, { "version": "26.3", "version_type": "release" }]),
            );
        let body = app
            .get(url(&server, "/environment"))
            .acting_as(&owner)
            .await
            .assert_ok()
            .json();
        assert_eq!(body["game_versions"], json!(["26.3"]));
        assert_eq!(body["curseforge_enabled"], false);
        (body["loader"].clone(), body["game_version"].clone())
    };

    let paper = detected(
        &[(
            "/",
            &[("version_history.json", false), ("plugins", true), ("versions", true)],
        )],
        r#"{"currentVersion":"1.21.11-69-abc (MC: 1.21.11)"}"#,
    )
    .await;
    assert_eq!(paper, (json!("paper"), json!("1.21.11")));

    // A version history without a version in it.
    let unreadable = detected(
        &[
            ("/", &[("version_history.json", false), ("versions", true)]),
            ("/versions", &[("26.3", true)]),
        ],
        "{}",
    )
    .await;
    assert_eq!(unreadable, (json!("paper"), json!("26.3")));

    // Without a version history, Paper's settings tell it from Spigot, and its jar from Folia.
    for (config, jar, loader) in [
        ("paper-global.yml", "paper-26.3.jar", "paper"),
        ("paper-global.yml", "folia-26.3.jar", "folia"),
        ("some-plugin.yml", "spigot-26.3.jar", "spigot"),
    ] {
        let found = detected(
            &[
                (
                    "/",
                    &[
                        ("bukkit.yml", false),
                        ("spigot.yml", false),
                        ("config", true),
                        ("versions", true),
                    ],
                ),
                ("/config", &[(config, false)]),
                ("/versions", &[("26.3", true)]),
                ("/versions/26.3", &[(jar, false)]),
            ],
            "",
        )
        .await;
        assert_eq!(found, (json!(loader), json!("26.3")));
    }

    // The folder of the version it was updated from is still there.
    let fabric = detected(
        &[
            ("/", &[("fabric-server-launch.jar", false), ("versions", true)]),
            ("/versions", &[("1.21.4", true), ("1.21.1", true), ("notes", true)]),
        ],
        "",
    )
    .await;
    assert_eq!(fabric, (json!("fabric"), json!("1.21.1")));

    let neoforge = detected(
        &[
            ("/", &[("libraries", true)]),
            ("/libraries", &[("net", true)]),
            ("/libraries/net", &[("minecraft", true), ("neoforged", true)]),
            ("/libraries/net/minecraft", &[("server", true)]),
            ("/libraries/net/minecraft/server", &[("1.21.1-20240808.144430", true)]),
        ],
        "",
    )
    .await;
    assert_eq!(neoforge, (json!("neoforge"), json!("1.21.1")));

    assert_eq!(
        detected(&[("/", &[("velocity.toml", false)])], "").await,
        (json!("velocity"), json!(null))
    );
    assert_eq!(detected(&[("/", &[])], "").await, (json!(null), json!(null)));

    Ok(())
}

#[laravel::test]
async fn searches_ask_for_what_the_server_can_run(app: Application) -> laravel::Result<()> {
    let (owner, server) = server_with(&["eula"]).await?;
    let http = client::fake().with(
        "api.modrinth.com/v2/search*",
        json!({ "total_hits": 41, "hits": [{
            "project_id": "Vebnzrzj", "slug": "luckperms", "title": "LuckPerms", "description": "Permissions",
            "author": "lucko", "icon_url": "", "downloads": 3314742, "date_modified": "2026-12-10T20:31:20.626025+00:00",
        }] }),
    );
    let search = url(
        &server,
        "?provider=modrinth&loader=paper&game_version=1.21.1&query=luck&page=2",
    );

    let page = app.get(&search).acting_as(&owner).await.assert_ok().json();

    assert_eq!(page["has_more"], true);
    assert_eq!(page["data"][0]["name"], "LuckPerms");
    assert_eq!(page["data"][0]["icon_url"], json!(null));
    assert_eq!(page["data"][0]["page_url"], "https://modrinth.com/project/luckperms");
    http.assert_sent(|request| {
        let url = request.url();
        [
            "categories%3Abukkit",
            "versions%3A1.21.1",
            "project_type%3Aplugin",
            "offset=20",
            "query=luck",
        ]
        .iter()
        .all(|part| url.contains(part))
    });

    app.get(&search).acting_as(&owner).await.assert_ok();
    http.assert_sent_count(1);

    // Hangar has no Fabric mods.
    app.get(url(&server, "?provider=hangar&loader=fabric"))
        .acting_as(&owner)
        .await
        .assert_unprocessable();
    app.get(url(&server, "?provider=curseforge&loader=fabric"))
        .acting_as(&owner)
        .await
        .assert_status(409);

    Ok(())
}

#[laravel::test]
async fn hangar_releases_come_before_snapshots(app: Application) -> laravel::Result<()> {
    let (owner, server) = server_with(&["eula"]).await?;
    let hangar = |name: &str, channel: &str, external: bool| {
        json!({ "pagination": { "count": 1 }, "result": [{
            "id": 5, "name": name, "createdAt": "2026-12-19T19:59:46.550808Z", "channel": { "name": channel },
            "downloads": { "PAPER": if external {
                json!({ "fileInfo": null, "externalUrl": "https://example.com/x.jar", "downloadUrl": null })
            } else {
                json!({ "fileInfo": { "name": "Via.jar", "sizeBytes": 9 }, "externalUrl": null,
                        "downloadUrl": "https://hangarcdn.papermc.io/plugins/Via.jar" })
            } },
            "pluginDependencies": { "PAPER": [
                { "name": "ViaBackwards", "projectId": 12, "required": false },
                { "name": "Vault", "projectId": null, "required": true },
            ] },
            "platformDependencies": { "PAPER": ["1.21.1"] },
        }] })
    };
    let versions = url(&server, "/hangar/31/versions?loader=paper");

    let http = client::fake().with("*channel=Release*", hangar("5.13.2", "Release", false));
    let list = app.get(&versions).acting_as(&owner).await.assert_ok().json();
    assert_eq!(list[0]["name"], "5.13.2");
    assert_eq!(list[0]["file"]["name"], "Via.jar");
    assert_eq!(
        list[0]["dependencies"],
        json!([{ "project_id": null, "name": "Vault" }])
    );
    drop(http);

    // Only snapshots, hosted elsewhere.
    let _http = client::fake()
        .with(
            "*channel=Release*",
            json!({ "pagination": { "count": 0 }, "result": [] }),
        )
        .with("*", hangar("6-SNAPSHOT", "Snapshot", true));
    let list = app
        .get(url(&server, "/hangar/32/versions?loader=paper"))
        .acting_as(&owner)
        .await
        .assert_ok()
        .json();
    assert_eq!(list[0]["channel"], "beta");
    assert_eq!(list[0]["file"], json!(null));

    app.get(url(&server, "/hangar/not-a-number/versions?loader=paper"))
        .acting_as(&owner)
        .await
        .assert_not_found();

    Ok(())
}

#[laravel::test]
async fn addons_install_update_and_are_removed(app: Application) -> laravel::Result<()> {
    let (owner, server) = server_with(&["eula"]).await?;
    let install = |version: Option<&str>| json!({ "provider": "modrinth", "project_id": "luckperms", "version_id": version, "loader": "paper" });
    let http = client::fake()
        .with(
            "api.modrinth.com/v2/project/luckperms/version*",
            json!([
                version("beta", "beta", "LuckPerms-6.jar", "https://cdn.modrinth.com/6.jar"),
                version("new", "release", "LuckPerms-5.5.jar", JAR),
                version(
                    "old",
                    "release",
                    "LuckPerms-5.4.jar",
                    "https://cdn.modrinth.com/5.4.jar"
                ),
                version("bad", "release", "Evil.jar", "https://evil.example/Evil.jar"),
            ]),
        )
        .with(
            "api.modrinth.com/v2/projects*",
            json!([{ "id": "P7dR8mSH", "title": "Fabric API", "description": "", "downloads": 1 }]),
        )
        .with("api.modrinth.com/v2/project/luckperms", project())
        .with(
            "*/files/list-directory*",
            listing(&[
                ("/", &[("plugins", true)]),
                (
                    "/plugins",
                    &[("LuckPerms-5.4.jar", false), ("ByHand.jar", false), ("LuckPerms", true)],
                ),
            ]),
        )
        .with("*/files/*", client::response().status(204));

    let versions = app
        .get(url(&server, "/modrinth/luckperms/versions?loader=paper"))
        .acting_as(&owner)
        .await
        .assert_ok()
        .json();
    assert_eq!(
        versions[1]["dependencies"],
        json!([{ "project_id": "P7dR8mSH", "name": "Fabric API" }])
    );
    // Not on Modrinth's own file host.
    assert_eq!(versions[3]["file"], json!(null));

    app.post(url(&server, ""))
        .acting_as(&owner)
        .json(install(Some("bad")))
        .await
        .assert_status(409);
    app.post(url(&server, ""))
        .acting_as(&owner)
        .json(install(Some("gone")))
        .await
        .assert_not_found();

    let installed = app
        .post(url(&server, ""))
        .acting_as(&owner)
        .json(install(Some("old")))
        .await
        .assert_created()
        .json();
    assert_eq!(installed["file"], "LuckPerms-5.4.jar");
    http.assert_not_sent(|request| request.url().ends_with("/files/delete"));

    let list = app
        .get(url(&server, "/installed?folder=plugins"))
        .acting_as(&owner)
        .await
        .assert_ok()
        .json();
    assert_eq!(list.as_array().unwrap().len(), 2);
    assert_eq!(list[0]["source"]["name"], "LuckPerms");
    assert_eq!(list[0]["source"]["version_id"], "old");
    assert_eq!(list[1]["source"], json!(null));

    // Without a version, the newest release, which replaces the old file.
    app.post(url(&server, ""))
        .acting_as(&owner)
        .json(install(None))
        .await
        .assert_created();
    http.assert_sent(|request| {
        request.url().ends_with("/files/pull")
            && request.json::<serde_json::Value>().is_ok_and(|body| {
                body == json!({
                    "url": JAR, "root": "/plugins", "file_name": "LuckPerms-5.5.jar",
                    "use_header": false, "foreground": true,
                })
            })
    });
    http.assert_sent(|request| {
        request.url().ends_with("/files/delete")
            && request
                .json::<serde_json::Value>()
                .is_ok_and(|body| body == json!({ "root": "/plugins", "files": ["LuckPerms-5.4.jar"] }))
    });
    assert_eq!(ServerAddon::query().count().await?, 1);

    app.delete(url(&server, "/installed/plugins/LuckPerms-5.5.jar"))
        .acting_as(&owner)
        .await
        .assert_no_content();
    assert_eq!(ServerAddon::query().count().await?, 0);
    app.delete(url(&server, "/installed/plugins/..%2Fserver.jar"))
        .acting_as(&owner)
        .await
        .assert_not_found();

    assert_eq!(
        events().await?,
        ["server:addon.install", "server:addon.update", "server:addon.remove"]
    );

    Ok(())
}

#[laravel::test]
async fn a_failed_download_changes_nothing(app: Application) -> laravel::Result<()> {
    let (owner, server) = server_with(&["eula"]).await?;
    let _http = client::fake()
        .with(
            "api.modrinth.com/v2/project/luckperms/version*",
            json!([version("new", "release", "LuckPerms-5.5.jar", JAR)]),
        )
        .with("api.modrinth.com/v2/projects*", json!([]))
        .with("api.modrinth.com/v2/project/luckperms", project())
        .with("*/files/pull", 500);

    let failed = app
        .post(url(&server, ""))
        .acting_as(&owner)
        .json(json!({ "provider": "modrinth", "project_id": "luckperms", "loader": "paper" }))
        .await
        .assert_status(502)
        .json();
    assert!(
        failed["message"]
            .as_str()
            .unwrap()
            .contains("couldn't download LuckPerms-5.5.jar")
    );

    assert_eq!(ServerAddon::query().count().await?, 0);
    assert!(events().await?.is_empty());

    Ok(())
}

#[laravel::test]
async fn only_minecraft_servers_and_people_with_access(app: Application) -> laravel::Result<()> {
    let _http = client::fake();
    let (owner, other_game) = server_with(&[]).await?;
    app.get(url(&other_game, "/environment"))
        .acting_as(&owner)
        .await
        .assert_not_found();

    let (_, proxy) = server_with(&["minecraft_addons"]).await?;
    let reader = User::factory().create().await?;
    create!(Subuser {
        user_id: reader.id,
        server_id: proxy.id,
        permissions: Json(vec![Permission::FileRead]),
    })
    .await?;
    let shown = app
        .get(format!("/api/v1/servers/{}", proxy.uuid))
        .acting_as(&reader)
        .await
        .assert_ok()
        .json();
    let capabilities = shown["capabilities"].as_array().unwrap();
    assert!(capabilities.contains(&json!("addons")) && !capabilities.contains(&json!("players")));

    app.post(url(&proxy, ""))
        .acting_as(&reader)
        .json(json!({ "provider": "modrinth", "project_id": "x", "loader": "velocity" }))
        .await
        .assert_forbidden();
    app.delete(url(&proxy, "/installed/plugins/a.jar"))
        .acting_as(&reader)
        .await
        .assert_forbidden();

    Ok(())
}

#[laravel::test]
async fn a_curseforge_key_turns_it_on(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let (owner, server) = server_with(&["eula"]).await?;
    let http = client::fake()
        .with("api.curseforge.com/v1/mods/search*", |request: &Request| {
            if request.has_header("x-api-key", "bad-key") {
                return client::response().status(403).body("Forbidden: API Key missing or invalid");
            }
            if request.has_header("x-api-key", "blocked-key") {
                return client::response().status(403);
            }
            client::response().json(json!({ "pagination": { "totalCount": 1 }, "data": [{
                "id": 238222, "name": "JEI", "summary": "Items", "links": { "websiteUrl": "https://www.curseforge.com/minecraft/mc-mods/jei" },
                "authors": [{ "name": "mezz" }], "logo": null, "downloadCount": 1234.0,
                "dateModified": "2026-08-24T14:15:22Z", "allowModDistribution": false,
            }] }))
        })
        .with(
            "api.curseforge.com/v1/mods/238222/files*",
            json!({ "pagination": { "totalCount": 1 }, "data": [{
                "id": 7, "displayName": "jei 19", "fileName": "jei.jar", "releaseType": 1,
                "fileDate": "2026-08-24T14:15:22Z", "fileLength": 10, "downloadUrl": null,
                "gameVersions": ["1.21.1", "NeoForge", "Server"], "dependencies": [{ "modId": 9, "relationType": 3 }],
            }] }),
        )
        .with(
            "api.curseforge.com/v1/mods",
            json!({ "data": [{ "id": 9, "name": "Library" }] }),
        );
    let save = async |key: serde_json::Value| {
        app.put("/api/v1/admin/settings/integrations")
            .acting_as(&admin)
            .json(json!({ "curseforge_key": key }))
            .await
    };

    for (key, reason) in [
        ("bad-key", "doesn't know this key"),
        ("blocked-key", "blocking this server"),
        ("two words", "no spaces"),
    ] {
        let refused = save(json!(key)).await.assert_unprocessable().json();
        let message = refused["errors"]["curseforge_key"][0].as_str().unwrap();
        assert!(message.contains(reason), "{message}");
    }
    assert!(Settings::load().await?.integrations.curseforge_key.is_none());

    let settings = save(json!("good-key")).await.assert_ok().json();
    assert_eq!(settings["integrations"], json!({ "has_curseforge_key": true }));
    let saved = Settings::load().await?.integrations.curseforge_key.unwrap();
    assert!(!saved.contains("good-key"));

    let page = app
        .get(url(&server, "?provider=curseforge&loader=neoforge&game_version=1.21.1"))
        .acting_as(&owner)
        .await
        .assert_ok()
        .json();
    assert_eq!(page["data"][0]["installable"], false);
    assert_eq!(page["data"][0]["downloads"], 1234);
    http.assert_sent(|request| {
        request.url().contains("modLoaderType=6")
            && request.url().contains("classId=6")
            && request.has_header("x-api-key", "good-key")
    });

    let versions = app
        .get(url(&server, "/curseforge/238222/versions?loader=neoforge"))
        .acting_as(&owner)
        .await
        .assert_ok()
        .json();
    assert_eq!(versions[0]["game_versions"], json!(["1.21.1"]));
    assert_eq!(versions[0]["file"], json!(null));
    assert_eq!(
        versions[0]["dependencies"],
        json!([{ "project_id": "9", "name": "Library" }])
    );
    http.assert_sent(|request| request.method() == Method::POST && request.url().ends_with("/v1/mods"));

    save(json!("")).await.assert_ok();
    assert!(Settings::load().await?.integrations.curseforge_key.is_none());

    Ok(())
}
