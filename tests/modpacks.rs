use std::io::Write;

use app::models::{ActivityLog, Allocation, Egg, Node, Server, ServerModpack, Subuser, User};
use app::permissions::Permission;
use flate2::{Compression, write::DeflateEncoder};
use laravel::db::Json;
use laravel::http::client::{self, Request};
use laravel::model::{create, update};
use laravel::testing::prelude::*;

const SHA1: &str = "da39a3ee5e6b4b0d3255bfef95601890afd80709";

async fn server_with(features: &[&str]) -> laravel::Result<(User, Node, Server)> {
    let owner = User::factory().create().await?;
    let node = create!(Node::factory() { name: "Frankfurt", fqdn: "node.example.com" }).await?;
    let egg = create!(Egg::factory() {
        features: Json(features.iter().map(|feature| (*feature).to_owned()).collect::<Vec<_>>()),
    })
    .await?;
    let allocation = create!(Allocation::factory() { node: &node }).await?;
    let server = create!(Server::factory() {
        node: &node, egg: &egg, allocation: &allocation, owner: &owner,
        startup: "java -jar server.jar", image: "ghcr.io/example/java:8",
    })
    .await?;

    Ok((owner, node, server))
}

fn url(server: &Server, path: &str) -> String {
    format!("/api/v1/servers/{}/{path}", server.uuid)
}

/// A zip with these files, each one compressed.
fn zip(files: &[(&str, &str)]) -> Vec<u8> {
    let (mut bytes, mut list) = (Vec::new(), Vec::new());
    for (name, contents) in files {
        let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(contents.as_bytes()).unwrap();
        let data = encoder.finish().unwrap();
        let offset = u32::try_from(bytes.len()).unwrap();
        // Version, flags, method, time, date, checksum (not looked at), sizes, and the name's and extras' length.
        let mut shared = vec![20, 0, 0, 0, 8, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        shared.extend(u32::try_from(data.len()).unwrap().to_le_bytes());
        shared.extend(u32::try_from(contents.len()).unwrap().to_le_bytes());
        shared.extend(u16::try_from(name.len()).unwrap().to_le_bytes());

        bytes.extend(b"PK\x03\x04");
        bytes.extend(&shared);
        // Extras here and not in the list, as real archives have.
        bytes.extend([4, 0]);
        bytes.extend(name.as_bytes());
        bytes.extend([0; 4]);
        bytes.extend(&data);

        list.extend(b"PK\x01\x02\x14\x00");
        list.extend(&shared);
        list.extend([0; 12]);
        list.extend(offset.to_le_bytes());
        list.extend(name.as_bytes());
    }
    let offset = u32::try_from(bytes.len()).unwrap();
    let count = u16::try_from(files.len()).unwrap().to_le_bytes();
    bytes.extend(&list);
    bytes.extend(b"PK\x05\x06\0\0\0\0");
    bytes.extend(count);
    bytes.extend(count);
    bytes.extend(u32::try_from(list.len()).unwrap().to_le_bytes());
    bytes.extend(offset.to_le_bytes());
    bytes.extend([0, 0]);
    bytes
}

/// A file host that sends the part it's asked for.
fn host(file: Vec<u8>) -> impl Fn(&Request) -> client::FakeResponse {
    move |request| {
        let range = request
            .header("range")
            .expect("the whole file was asked for")
            .to_owned();
        let (start, end) = range.trim_start_matches("bytes=").split_once('-').unwrap();
        let (start, end): (usize, usize) = (start.parse().unwrap(), end.parse().unwrap());
        client::response().status(206).body(file[start..=end].to_vec())
    }
}

/// What Wings would run for the server.
async fn script(app: &Application, node: &Node, server: &Server) -> serde_json::Value {
    app.get(format!("/api/remote/servers/{}/install", server.uuid))
        .header(
            "authorization",
            format!("Bearer {}.{}", node.daemon_token_id, node.daemon_token.as_str()),
        )
        .await
        .assert_ok()
        .json()
}

async fn installed(app: &Application, node: &Node, server: &Server) {
    app.post(format!("/api/remote/servers/{}/install", server.uuid))
        .header(
            "authorization",
            format!("Bearer {}.{}", node.daemon_token_id, node.daemon_token.as_str()),
        )
        .json(json!({ "successful": true, "reinstall": true }))
        .await
        .assert_no_content();
}

fn mrpack(files: serde_json::Value) -> Vec<u8> {
    let index = json!({
        "formatVersion": 1, "game": "minecraft", "name": "Pack", "files": files,
        "dependencies": { "minecraft": "1.21.1", "fabric-loader": "0.16.10" },
    });
    zip(&[
        ("modrinth.index.json", &index.to_string()),
        ("overrides/config/a.toml", "a = 1"),
        ("server-overrides/server.properties", "motd=Pack"),
    ])
}

fn mod_file(name: &str, server: &str) -> serde_json::Value {
    json!({
        "path": format!("mods/{name}"), "hashes": { "sha1": SHA1, "sha512": "x" },
        "env": { "client": "required", "server": server },
        "downloads": [format!("https://cdn.modrinth.com/data/x/{name}")], "fileSize": 3,
    })
}

fn modrinth(pack: Vec<u8>, reinstall: u16) -> client::HttpFake {
    let size = pack.len();
    let version = move |id: &str| {
        json!({
            "id": id, "project_id": "PACK", "version_number": format!("v-{id}"), "version_type": "release",
            "date_published": "2026-12-10T20:31:06Z", "game_versions": ["1.21.1"],
            "files": [{
                "url": "https://cdn.modrinth.com/data/PACK/pack.mrpack", "filename": "pack.mrpack",
                "primary": true, "size": size, "hashes": { "sha1": SHA1 },
            }],
        })
    };
    client::fake()
        .with("*/v2/project/PACK/version*", json!([version("new"), version("old")]))
        .with("*/v2/version/new", version("new"))
        .with("*/v2/version/old", version("old"))
        .with(
            "*/v2/project/PACK",
            json!({ "id": "PACK", "slug": "pack", "title": "The Pack", "description": "", "icon_url": null,
                "downloads": 1, "updated": null }),
        )
        .with("https://cdn.modrinth.com/*", host(pack))
        .with("*/reinstall", reinstall)
}

fn install(version: &str, delete_files: bool) -> serde_json::Value {
    json!({ "provider": "modrinth", "project_id": "PACK", "version_id": version, "delete_files": delete_files })
}

#[laravel::test]
async fn a_pack_is_installed_updated_and_removed(app: Application) -> laravel::Result<()> {
    let (owner, node, server) = server_with(&["eula"]).await?;
    let pack = mrpack(json!([
        mod_file("both.jar", "required"),
        mod_file("menu.jar", "unsupported")
    ]));
    let _http = modrinth(pack, 202);

    app.post(url(&server, "modpack"))
        .acting_as(&owner)
        .json(install("old", true))
        .await
        .assert_accepted()
        .assert_json_path("status", json!("installing"))
        .assert_json_path("image", json!("ghcr.io/pterodactyl/yolks:java_21"));

    let first = script(&app, &node, &server).await;
    assert_eq!(first["container_image"], "eclipse-temurin:21-jdk");
    assert_eq!(first["entrypoint"], "bash");
    let text = first["script"].as_str().unwrap();
    assert!(text.starts_with("KEEP=nothing\n"));
    assert!(text.contains("url = \"https://cdn.modrinth.com/data/x/both.jar\"\noutput = \"mods/both.jar\""));
    assert!(!text.contains("menu.jar"));
    assert!(text.contains(&format!("{SHA1}  mods/both.jar")));
    assert!(text.contains("https://meta.fabricmc.net/v2/versions/loader/1.21.1/0.16.10/"));
    let (ours, servers) = (text.find("/'overrides'/."), text.find("/'server-overrides'/."));
    assert!(ours.is_some() && ours < servers);

    // Reinstalling later must never delete the world again.
    installed(&app, &node, &server).await;
    let again = script(&app, &node, &server).await;
    assert!(again["script"].as_str().unwrap().starts_with("KEEP=pack\n"));

    app.post(url(&server, "modpack"))
        .acting_as(&owner)
        .json(install("new", false))
        .await
        .assert_accepted();
    let update = script(&app, &node, &server).await;
    assert!(update["script"].as_str().unwrap().starts_with("KEEP=pack\n"));
    installed(&app, &node, &server).await;

    let row = ServerModpack::query().first_or_fail().await?;
    let finished = row.install_id.to_string() + "\n";
    for (marker, complete) in [
        (Some(finished), true),
        (Some("another".to_owned()), false),
        (None, false),
    ] {
        let listed: Vec<_> = marker
            .iter()
            .map(|_| {
                json!({
                    "name": ".modpack", "created": "", "modified": "", "mode": "-rw-r--r--", "mode_bits": "644",
                    "size": 37, "directory": false, "file": true, "symlink": false, "mime": "text/plain",
                })
            })
            .collect();
        // Wings' answer when the file isn't there.
        let contents = marker.map_or_else(
            || client::response().status(500).json(json!({ "error": "unexpected" })),
            |marker| client::response().body(marker),
        );
        let _http = client::fake()
            .with("*/files/list-directory*", json!(listed))
            .with("*/files/contents*", contents);
        app.get(url(&server, "modpack"))
            .acting_as(&owner)
            .await
            .assert_ok()
            .assert_json_path("modpack.name", json!("The Pack"))
            .assert_json_path("modpack.version_name", json!("v-new"))
            .assert_json_path("modpack.complete", json!(complete));
    }

    app.delete(url(&server, "modpack"))
        .acting_as(&owner)
        .await
        .assert_no_content();
    let server = Server::find_or_fail(server.id).await?;
    assert_eq!(server.startup, "java -jar server.jar");
    assert_eq!(server.image, "ghcr.io/example/java:8");
    app.get(url(&server, "modpack"))
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_json(json!({ "modpack": null }));

    let events: Vec<String> = ActivityLog::query()
        .order_by(ActivityLog::id)
        .get()
        .await?
        .into_iter()
        .map(|log| log.event)
        .collect();
    assert_eq!(
        events,
        [
            "server:modpack.install",
            "server:modpack.install",
            "server:modpack.remove"
        ]
    );

    Ok(())
}

#[laravel::test]
async fn nothing_changes_when_wings_cant_be_reached(app: Application) -> laravel::Result<()> {
    let (owner, _, mut server) = server_with(&["eula"]).await?;
    let _http = modrinth(mrpack(json!([])), 500);

    app.post(url(&server, "modpack"))
        .acting_as(&owner)
        .json(install("new", false))
        .await
        .assert_status(502);
    let after = Server::find_or_fail(server.id).await?;
    assert_eq!(
        (after.startup, after.image, after.status),
        (server.startup.clone(), server.image.clone(), None)
    );
    assert!(ServerModpack::query().first().await?.is_none());

    update!(server { skip_scripts: true }).await?;
    app.post(url(&server, "modpack"))
        .acting_as(&owner)
        .json(install("new", false))
        .await
        .assert_status(409);

    Ok(())
}

#[laravel::test]
async fn packs_that_reach_outside_the_server_are_refused(app: Application) -> laravel::Result<()> {
    let (owner, _, server) = server_with(&["eula"]).await?;
    let mut outside = mod_file("a.jar", "required");
    outside["path"] = json!("mods/../../etc/cron.d/x");
    let mut elsewhere = mod_file("a.jar", "required");
    elsewhere["downloads"] = json!(["http://169.254.169.254/latest/meta-data"]);

    for file in [outside, elsewhere] {
        let _http = modrinth(mrpack(json!([file])), 202);
        app.post(url(&server, "modpack"))
            .acting_as(&owner)
            .json(install("new", false))
            .await
            .assert_status(422);
    }

    Ok(())
}

#[laravel::test]
async fn ftb_packs_are_listed_and_installed(app: Application) -> laravel::Result<()> {
    let (owner, node, server) = server_with(&["eula"]).await?;
    let targets = json!([
        { "name": "minecraft", "version": "1.16.5", "type": "game" },
        { "name": "forge", "version": "36.2.39", "type": "modloader" },
        { "name": "java", "version": "8.0.312+7", "type": "runtime" },
    ]);
    let file = |name: &str, client: bool| {
        json!({
            "path": "./mods/", "name": name, "url": format!("https://files.feed-the-beast.com/{name}"), "mirrors": [],
            "sha1": SHA1, "size": 3, "clientonly": client, "serveronly": false, "optional": false, "type": "mod",
        })
    };
    let _http = client::fake()
        .with("*/modpack/popular/installs/*", json!({ "packs": [7], "total": 1 }))
        .with(
            "*/modpack/7/70",
            json!({ "targets": targets, "files": [file("it's a mod.jar", false), file("menu.jar", true)] }),
        )
        .with(
            "*/modpack/7",
            json!({
                "id": 7, "name": "FTB Test", "slug": "ftb-test", "synopsis": "Blocks", "installs": 9, "updated": 1797854400,
                "art": [{ "url": "https://cdn.feed-the-beast.com/a.png", "type": "square" }],
                "versions": [
                    { "id": 60, "name": "0.9", "type": "beta", "updated": 1700000000, "targets": targets },
                    { "id": 70, "name": "1.0", "type": "release", "updated": 1790000000, "targets": targets,
                      "specs": { "minimum": 4096, "recommended": 6144 } },
                ],
            }),
        )
        .with("*/reinstall", 202);

    app.get(url(&server, "modpacks?provider=ftb"))
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_json_path("data.0.name", json!("FTB Test"))
        .assert_json_path("has_more", json!(false));
    app.get(url(&server, "modpacks/ftb/7/versions"))
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_json_path("0.id", json!("70"))
        .assert_json_path("0.memory", json!(6144))
        .assert_json_path("0.game_versions", json!(["1.16.5"]));
    app.post(url(&server, "modpack"))
        .acting_as(&owner)
        .json(json!({ "provider": "ftb", "project_id": "7", "version_id": "70" }))
        .await
        .assert_accepted()
        .assert_json_path("image", json!("ghcr.io/pterodactyl/yolks:java_8"));

    let install = script(&app, &node, &server).await;
    let text = install["script"].as_str().unwrap();
    assert!(text.starts_with("KEEP=files\n"));
    assert!(text.contains("./mods/it's a mod.jar\n"));
    assert!(!text.contains("menu.jar"));
    assert!(text.contains("forge/1.16.5-36.2.39/forge-1.16.5-36.2.39-installer.jar"));
    let server = Server::find_or_fail(server.id).await?;
    assert!(server.startup.contains("-jar modpack_server.jar"), "{}", server.startup);

    Ok(())
}

#[laravel::test]
async fn curseforge_packs_use_the_server_files_when_theyre_complete(app: Application) -> laravel::Result<()> {
    let (owner, node, server) = server_with(&["eula"]).await?;
    {
        let _http = client::fake().with("*/v1/mods/search*", json!({ "data": [] }));
        app.put("/api/v1/admin/settings/integrations")
            .acting_as(&User::factory().admin().create().await?)
            .json(json!({ "curseforge_key": "good-key" }))
            .await
            .assert_ok();
    }

    let manifest = json!({
        "minecraft": { "version": "1.20.1", "modLoaders": [{ "id": "forge-47.2.0", "primary": true }] },
        "files": [
            { "projectID": 11, "fileID": 111, "required": true },
            { "projectID": 12, "fileID": 121, "required": true },
            { "projectID": 13, "fileID": 131, "required": true },
        ],
        "overrides": "overrides",
    });
    let players = zip(&[
        ("manifest.json", &manifest.to_string()),
        ("overrides/config/a.toml", ""),
    ]);
    let complete = zip(&[("Pack-1/mods/a.jar", "x"), ("Pack-1/start.sh", "x")]);
    // Only a script that downloads the rest.
    let bare = zip(&[("start.sh", "x")]);
    let file = |id: u64, project: u64, name: &str, size: usize| {
        json!({
            "id": id, "modId": project, "displayName": name, "fileName": name, "releaseType": 1,
            "fileDate": "2026-12-10T20:31:06Z", "fileLength": size, "gameVersions": ["1.20.1", "Forge"],
            "downloadUrl": format!("https://edge.forgecdn.net/files/{id}/{name}"),
            "hashes": [{ "value": SHA1, "algo": 1 }], "serverPackFileId": null, "isServerPack": false,
        })
    };
    let mut blocked = file(121, 12, "blocked.jar", 3);
    blocked["downloadUrl"] = json!(null);
    let mut pack = file(500, 5, "pack.zip", players.len());
    pack["serverPackFileId"] = json!(501);

    for (server_files, whole) in [(complete, true), (bare, false)] {
        let _http = client::fake()
            .with("*/v1/mods/5/files/500", json!({ "data": pack }))
            .with(
                "*/v1/mods/5/files/501",
                json!({ "data": file(501, 5, "server.zip", server_files.len()) }),
            )
            .with("*/v1/mods/5/files?*", json!({ "data": [pack] }))
            .with(
                "*/v1/mods/files",
                json!({ "data": [file(111, 11, "good.jar", 3), blocked, file(131, 13, "pretty.zip", 3)] }),
            )
            .with(
                "*/v1/mods/5",
                json!({ "data": { "id": 5, "name": "CF Pack", "links": { "websiteUrl": "https://www.curseforge.com/p" } } }),
            )
            .with(
                "*/v1/mods",
                json!({ "data": [
                    { "id": 11, "name": "Good", "classId": 6 },
                    { "id": 12, "name": "Blocked", "classId": 6, "links": { "websiteUrl": "https://www.curseforge.com/b" } },
                    { "id": 13, "name": "Pretty", "classId": 12 },
                ] }),
            )
            .with("mediafilez.forgecdn.net/*/pack.zip", host(players.clone()))
            .with("mediafilez.forgecdn.net/*/server.zip", host(server_files))
            .with("*/reinstall", 202);
        app.post(url(&server, "modpack"))
            .acting_as(&owner)
            .json(json!({ "provider": "curseforge", "project_id": "5", "version_id": "500" }))
            .await
            .assert_accepted();

        let install = script(&app, &node, &server).await;
        let text = install["script"].as_str().unwrap();
        assert!(text.contains("forge/1.20.1-47.2.0/"));
        assert_eq!(text.contains("server.zip"), whole);
        // The API's addresses are on a host that no longer has the files.
        assert!(text.contains("https://mediafilez.forgecdn.net/files/"));
        assert!(!text.contains("edge.forgecdn.net"));
        assert_eq!(text.contains("/'Pack-1'/."), whole);
        assert_eq!(text.contains("mods/good.jar"), !whole);
        assert_eq!(text.contains("/'overrides'/."), !whole);
        assert!(!text.contains("pretty.zip"));
        let missing = ServerModpack::query().first_or_fail().await?.missing.0;
        assert_eq!(missing.len(), usize::from(!whole));
        if let Some(missing) = missing.first() {
            assert_eq!(missing.name, "Blocked");
            assert_eq!(missing.page_url, "https://www.curseforge.com/b");
        }
        installed(&app, &node, &server).await;
    }
    let server = Server::find_or_fail(server.id).await?;
    assert_eq!(server.image, "ghcr.io/pterodactyl/yolks:java_17");
    assert!(server.startup.ends_with("@modpack_args.txt nogui"));

    Ok(())
}

#[laravel::test]
async fn only_those_who_may_can_install_and_only_on_minecraft(app: Application) -> laravel::Result<()> {
    let (_, _, server) = server_with(&["eula"]).await?;
    let helper = User::factory().create().await?;
    create!(Subuser {
        user_id: helper.id,
        server_id: server.id,
        permissions: Json(vec![
            Permission::FileRead,
            Permission::FileCreate,
            Permission::SettingsReinstall
        ]),
    })
    .await?;
    app.post(url(&server, "modpack"))
        .acting_as(&helper)
        .json(install("new", false))
        .await
        .assert_forbidden();

    // A proxy takes plugins, but no modpacks.
    for features in [&["minecraft_addons"][..], &[]] {
        let owner_and_server = server_with(features).await?;
        app.get(url(&owner_and_server.2, "modpacks?provider=ftb"))
            .acting_as(&owner_and_server.0)
            .await
            .assert_not_found();
    }

    Ok(())
}
