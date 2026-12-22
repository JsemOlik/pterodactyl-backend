use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use app::models::{ActivityLog, Allocation, Egg, Node, Server, Subuser, User};
use app::permissions::Permission;
use laravel::db::Json;
use laravel::http::client::{self, Request};
use laravel::model::create;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;

/// The files on a server, by path without the first slash. Folders are whatever is in front of a file's name.
type Files = Arc<Mutex<BTreeMap<String, String>>>;

struct Setup {
    owner: User,
    server: Server,
    files: Files,
    state: Arc<Mutex<&'static str>>,
    _http: client::HttpFake,
}

fn unescape(text: &str) -> String {
    let url = format!("http://x/?q={text}");
    laravel::http::client::reqwest::Url::parse(&url)
        .unwrap()
        .query_pairs()
        .next()
        .unwrap()
        .1
        .into_owned()
}

/// Enough of Wings to see what the panel does to a server's files. `unpacked` is what's in every archive.
fn wings(files: &Files, unpacked: &[&str], request: &Request) -> client::FakeResponse {
    let mut files = files.lock().unwrap();
    let url = request.url();
    let endpoint = url.split("/files/").nth(1).unwrap().split('?').next().unwrap();
    let query = |name: &str| {
        let value = url.split(&format!("{name}=")).nth(1).unwrap();
        unescape(value.split('&').next().unwrap()).trim_matches('/').to_owned()
    };
    let body: serde_json::Value = serde_json::from_slice(request.body()).unwrap_or_default();
    let join = |root: &str, name: &str| {
        format!("{}/{name}", root.trim_matches('/'))
            .trim_matches('/')
            .to_owned()
    };
    let names = |body: &serde_json::Value| -> Vec<String> {
        body["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|file| join(body["root"].as_str().unwrap(), file.as_str().unwrap()))
            .collect()
    };
    let within = |path: &str, folder: &str| path == folder || path.starts_with(&format!("{folder}/"));
    match endpoint {
        "list-directory" => {
            let folder = query("directory");
            let mut entries = BTreeMap::new();
            for path in files.keys() {
                let rest = if folder.is_empty() {
                    Some(path.as_str())
                } else {
                    path.strip_prefix(&format!("{folder}/"))
                };
                if let Some(rest) = rest {
                    let (name, directory) = rest.split_once('/').map_or((rest, false), |(name, _)| (name, true));
                    entries.insert(name.to_owned(), directory);
                }
            }
            if entries.is_empty() && !folder.is_empty() {
                return client::response().status(500).json(json!({ "error": "unexpected" }));
            }
            let entries: Vec<_> = entries
                .into_iter()
                // Keeps an empty folder there.
                .filter(|(name, _)| !name.is_empty())
                .map(|(name, directory)| {
                    json!({
                        "name": name, "created": "2026-12-01T10:00:00Z", "modified": "2026-12-01T10:00:00Z",
                        "mode": "x", "mode_bits": "644", "size": if directory { 4096 } else { 10 },
                        "directory": directory, "file": !directory, "symlink": false, "mime": "x",
                    })
                })
                .collect();
            return client::response().json(json!(entries));
        }
        "contents" => return client::response().body(files[&query("file")].clone()),
        "write" => {
            let text = String::from_utf8_lossy(request.body()).into_owned();
            files.insert(query("file"), text);
        }
        "create-directory" => {
            files.insert(format!("{}/", body["name"].as_str().unwrap()), String::new());
        }
        "delete" => {
            for name in names(&body) {
                files.retain(|path, _| !within(path, &name));
            }
        }
        "rename" => {
            for file in body["files"].as_array().unwrap() {
                let root = body["root"].as_str().unwrap();
                let from = join(root, file["from"].as_str().unwrap());
                let to = join(root, file["to"].as_str().unwrap());
                assert!(!files.keys().any(|path| within(path, &to)), "{to} is already there");
                let moved: Vec<_> = files.keys().filter(|path| within(path, &from)).cloned().collect();
                assert!(!moved.is_empty(), "{from} isn't there");
                for path in moved {
                    let contents = files.remove(&path).unwrap();
                    files.insert(path.replacen(&from, &to, 1), contents);
                }
            }
        }
        "decompress" => {
            let root = body["root"].as_str().unwrap();
            assert!(files.contains_key(&join(root, body["file"].as_str().unwrap())));
            if unpacked.is_empty() {
                return client::response().status(500).json(json!({ "error": "unexpected" }));
            }
            for path in unpacked {
                files.insert(join(root, path), "unpacked".to_owned());
            }
        }
        "compress" => {
            files.insert("archive-1.tar.gz".to_owned(), names(&body).join(","));
            return client::response().json(json!({
                "name": "archive-1.tar.gz", "created": "x", "modified": "x", "mode": "x", "mode_bits": "644",
                "size": 1, "directory": false, "file": true, "symlink": false, "mime": "x",
            }));
        }
        other => panic!("{other} isn't faked"),
    }
    client::response().status(204)
}

async fn setup(paths: &[(&str, &str)], unpacked: &'static [&'static str]) -> laravel::Result<Setup> {
    let owner = User::factory().create().await?;
    let node = create!(Node::factory() { name: "Frankfurt", fqdn: "node.example.com" }).await?;
    let egg = create!(Egg::factory() { features: Json(vec!["eula".to_owned()]) }).await?;
    let allocation = create!(Allocation::factory() { node: &node }).await?;
    let server = create!(Server::factory() { node: &node, egg: &egg, allocation: &allocation, owner: &owner }).await?;

    let files: Files = Arc::new(Mutex::new(
        paths
            .iter()
            .map(|(path, text)| ((*path).to_owned(), (*text).to_owned()))
            .collect(),
    ));
    let state = Arc::new(Mutex::new("offline"));
    let (disk, reported) = (files.clone(), state.clone());
    let http = client::fake()
        .with("*/files/*", move |request: &Request| wings(&disk, unpacked, request))
        .with(&format!("*/api/servers/{}", server.uuid), move |_: &Request| {
            client::response()
                .json(json!({ "state": *reported.lock().unwrap(), "is_suspended": false, "utilization": {} }))
        });

    Ok(Setup {
        owner,
        server,
        files,
        state,
        _http: http,
    })
}

impl Setup {
    fn url(&self, path: &str) -> String {
        format!("/api/v1/servers/{}/worlds{path}", self.server.uuid)
    }

    async fn post(&self, app: &Application, path: &str, body: serde_json::Value) -> TestResponse {
        app.post(self.url(path)).acting_as(&self.owner).json(body).await
    }

    async fn worlds(&self, app: &Application) -> serde_json::Value {
        app.get(self.url("")).acting_as(&self.owner).await.assert_ok().json()
    }

    /// How the import or export went.
    async fn finished(&self, app: &Application) -> serde_json::Value {
        for _ in 0..200 {
            let task = self.worlds(app).await["task"].clone();
            if task["state"] != "running" {
                return task;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("it's still running");
    }

    fn paths(&self) -> Vec<String> {
        self.files.lock().unwrap().keys().cloned().collect()
    }

    fn properties(&self) -> String {
        self.files.lock().unwrap()["server.properties"].clone()
    }
}

const SERVER: [(&str, &str); 9] = [
    ("server.properties", "motd=Hi\nlevel-name=Survival\nlevel-seed=42\n"),
    ("Survival/level.dat", ""),
    ("Survival/region/r.0.0.mca", ""),
    ("Survival/datapacks/pack.zip", ""),
    ("Survival_nether/level.dat", ""),
    ("Survival_nether/DIM-1/region/r.0.0.mca", ""),
    ("creative/level.dat", ""),
    ("plugins/a.jar", ""),
    ("old.zip", ""),
];

#[laravel::test]
async fn worlds_are_found_with_their_dimensions(app: Application) -> laravel::Result<()> {
    let setup = setup(&SERVER, &[]).await?;

    let body = setup.worlds(&app).await;

    assert_eq!(body["active"], "Survival");
    assert_eq!(body["stopped"], true);
    assert_eq!(body["archives"][0]["file"], "old.zip");
    let worlds = body["worlds"].as_array().unwrap();
    assert_eq!(worlds.len(), 2);
    assert_eq!(worlds[0]["name"], "Survival");
    assert_eq!(worlds[0]["active"], true);
    assert_eq!(worlds[0]["folders"], json!(["Survival", "Survival_nether"]));
    assert_eq!(worlds[0]["size"], 50);
    assert_eq!(worlds[1]["name"], "creative");
    assert_eq!(worlds[1]["size"], 10);

    Ok(())
}

#[laravel::test]
async fn switching_and_making_worlds_only_changes_the_settings(app: Application) -> laravel::Result<()> {
    let setup = setup(&SERVER, &[]).await?;
    let before = setup.paths();
    let switch = async |name: &str| {
        app.put(setup.url("/active"))
            .acting_as(&setup.owner)
            .json(json!({ "name": name }))
            .await
    };

    *setup.state.lock().unwrap() = "running";
    switch("creative").await.assert_conflict();
    *setup.state.lock().unwrap() = "offline";
    switch("plugins").await.assert_not_found();
    switch("creative").await.assert_no_content();
    assert_eq!(setup.properties(), "motd=Hi\nlevel-name=creative\nlevel-seed=42\n");

    for taken in ["survival", "plugins", "old.zip", "../x", "x_nether"] {
        let refused = setup.post(&app, "", json!({ "name": taken })).await;
        assert_eq!(refused.status(), 422, "{taken}");
        assert!(refused.json()["errors"]["name"][0].is_string(), "{taken}");
    }
    // Without a seed the old one would make the same world again.
    setup
        .post(&app, "", json!({ "name": "Season 2" }))
        .await
        .assert_no_content();
    assert_eq!(setup.properties(), "motd=Hi\nlevel-name=Season 2\nlevel-seed=\n");
    assert_eq!(setup.paths(), before);
    assert_eq!(setup.worlds(&app).await["active"], "Season 2");

    Ok(())
}

#[laravel::test]
async fn resetting_and_deleting_take_only_that_world(app: Application) -> laravel::Result<()> {
    let setup = setup(&SERVER, &[]).await?;

    setup
        .post(&app, "/reset", json!({ "name": "creative" }))
        .await
        .assert_conflict();
    setup
        .post(&app, "/delete", json!({ "name": "Survival" }))
        .await
        .assert_conflict();
    assert_eq!(setup.paths().len(), SERVER.len());

    let reset = json!({ "name": "Survival", "seed": "7", "keep_settings": true });
    setup.post(&app, "/reset", reset).await.assert_no_content();
    setup
        .post(&app, "/delete", json!({ "name": "creative" }))
        .await
        .assert_no_content();

    assert_eq!(
        setup.paths(),
        [
            "Survival/datapacks/pack.zip",
            "old.zip",
            "plugins/a.jar",
            "server.properties"
        ]
    );
    assert!(setup.properties().contains("level-seed=7\n"));
    let events = ActivityLog::query()
        .order_by(ActivityLog::id)
        .pluck(ActivityLog::event)
        .await?;
    assert_eq!(events, ["server:world.reset", "server:world.delete"]);

    Ok(())
}

#[laravel::test]
async fn a_world_is_packed_with_its_dimensions(app: Application) -> laravel::Result<()> {
    let setup = setup(&SERVER, &[]).await?;

    // Works while people play.
    *setup.state.lock().unwrap() = "running";
    setup
        .post(&app, "/export", json!({ "name": "Survival" }))
        .await
        .assert_accepted();
    let task = setup.finished(&app).await;

    assert_eq!(task["state"], "done", "{task}");
    let file = task["file"].as_str().unwrap();
    assert!(file.starts_with("Survival 20") && file.ends_with(".tar.gz"), "{file}");
    assert_eq!(setup.files.lock().unwrap()[file], "Survival,Survival_nether");

    Ok(())
}

#[laravel::test]
async fn a_world_is_imported_from_wherever_it_is_in_the_archive(app: Application) -> laravel::Result<()> {
    const ALONE: &[&str] = &["level.dat", "region/r.mca"];
    const FOLDER: &[&str] = &["readme.txt", "maps/My Map/level.dat", "maps/My Map/region/r.mca"];
    const PAPER: &[&str] = &[
        "w/level.dat",
        "w/region/r.mca",
        "w_nether/level.dat",
        "w_the_end/level.dat",
    ];
    for (unpacked, expected) in [
        (ALONE, &["new/level.dat", "new/region/r.mca"][..]),
        (FOLDER, &["new/level.dat", "new/region/r.mca"]),
        (
            PAPER,
            &[
                "new/level.dat",
                "new/region/r.mca",
                "new_nether/level.dat",
                "new_the_end/level.dat",
            ],
        ),
    ] {
        let setup = setup(&[("old.zip", ""), ("keep.txt", "")], unpacked).await?;
        let input = json!({ "archive": "old.zip", "name": "new", "delete_archive": unpacked == PAPER });
        setup.post(&app, "/import", input).await.assert_accepted();
        let task = setup.finished(&app).await;

        assert_eq!(task["state"], "done", "{task}");
        let mut paths = setup.paths();
        paths.retain(|path| path != "keep.txt" && path != "old.zip" && !path.ends_with('/'));
        assert_eq!(paths, expected);
        assert_eq!(setup.paths().contains(&"old.zip".to_owned()), unpacked != PAPER);
    }

    Ok(())
}

#[laravel::test]
async fn a_bad_archive_leaves_everything_as_it_was(app: Application) -> laravel::Result<()> {
    const NOTHING: &[&str] = &["plugins/a.jar", "readme.txt"];
    const TWO: &[&str] = &["a/level.dat", "b/level.dat"];
    const BEDROCK: &[&str] = &["level.dat", "db/000001.ldb"];
    for (unpacked, reason) in [
        (&[][..], "couldn't be unpacked"),
        (NOTHING, "no Minecraft world"),
        (TWO, "more than one world in that archive: a, b"),
        (BEDROCK, "Bedrock"),
    ] {
        let setup = setup(&SERVER, unpacked).await?;
        let before = setup.paths();
        let input = json!({ "archive": "old.zip", "name": "new", "delete_archive": true });
        setup.post(&app, "/import", input).await.assert_accepted();
        let task = setup.finished(&app).await;

        assert_eq!(task["state"], "failed");
        assert!(task["error"].as_str().unwrap().contains(reason), "{task}");
        assert_eq!(setup.paths(), before);
        // And nothing is stuck.
        setup
            .post(&app, "/export", json!({ "name": "Survival" }))
            .await
            .assert_accepted();
        setup.finished(&app).await;
    }

    Ok(())
}

#[laravel::test]
async fn each_change_needs_its_permission(app: Application) -> laravel::Result<()> {
    let setup = setup(&SERVER, &[]).await?;
    let helper = User::factory().create().await?;
    create!(Subuser {
        user_id: helper.id,
        server_id: setup.server.id,
        permissions: Json(vec![Permission::FileRead]),
    })
    .await?;

    app.get(setup.url("")).acting_as(&helper).await.assert_ok();
    for path in ["", "/delete", "/reset", "/export", "/import"] {
        app.post(setup.url(path))
            .acting_as(&helper)
            .json(json!({ "name": "creative", "archive": "old.zip" }))
            .await
            .assert_forbidden();
    }
    app.put(setup.url("/active"))
        .acting_as(&helper)
        .json(json!({ "name": "creative" }))
        .await
        .assert_forbidden();

    Ok(())
}
