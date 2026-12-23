use std::sync::atomic::{AtomicUsize, Ordering};

use app::models::{ActivityLog, Allocation, Egg, Node, Server, Subuser, User};
use app::permissions::Permission;
use laravel::db::Json;
use laravel::http::client;
use laravel::model::create;
use laravel::testing::prelude::*;

const LOG: &str = "[12:00:00] [Server thread/INFO]: Done (5.1s)!\n\
    [12:30:05] [Server thread/WARN]: Can't keep up! Is the server overloaded? Running 2345ms or 46 ticks behind\n";

async fn server(features: &[&str]) -> laravel::Result<(User, Server)> {
    let owner = User::factory().create().await?;
    let node = create!(Node::factory() { fqdn: "node.example.com" }).await?;
    let egg = create!(Egg::factory() {
        features: Json(features.iter().map(|feature| (*feature).to_owned()).collect::<Vec<_>>()),
    })
    .await?;
    let allocation = create!(Allocation::factory() { node: &node }).await?;
    let server = create!(Server::factory() {
        node: &node, egg: &egg, allocation: &allocation, owner: &owner, cpu: 200, memory: 1024u64,
    })
    .await?;

    Ok((owner, server))
}

fn url(server: &Server) -> String {
    format!("/api/v1/servers/{}/performance", server.uuid)
}

fn entry(name: &str, directory: bool) -> serde_json::Value {
    json!({
        "name": name, "created": "", "modified": "", "mode": "", "mode_bits": "", "size": 1,
        "directory": directory, "file": !directory, "symlink": false, "mime": "",
    })
}

/// Wings with a running server that has `files` in its root, and writes `answer` after a command.
fn wings(server: &Server, state: &str, files: &[(&str, bool)], answer: &'static [&'static str]) -> client::HttpFake {
    let details = json!({
        "state": state, "is_suspended": false,
        "utilization": { "cpu_absolute": 195.0, "memory_bytes": 1_060_000_000u64 },
        "configuration": { "uuid": server.uuid.to_string() },
    });
    let root: Vec<_> = files.iter().map(|(name, directory)| entry(name, *directory)).collect();
    let looks = AtomicUsize::new(0);
    client::fake()
        .with("*/files/list-directory*", move |request: &client::Request| {
            let logs = request.url().ends_with("logs");
            client::response().json(if logs {
                json!([entry("latest.log", false)])
            } else {
                json!(root)
            })
        })
        .with("*/files/contents*", |request: &client::Request| {
            client::response().body(if request.url().ends_with("latest.log") {
                LOG
            } else {
                "view-distance=16\nsimulation-distance=12\n"
            })
        })
        .with("*/commands", 204)
        .with("*/logs", move |_: &client::Request| {
            let mut lines = vec!["[12:00:00 INFO]: TPS from last 1m, 5m, 15m: 1.0, 1.0, 1.0"];
            // The answer takes a moment, and the old one above isn't it.
            if looks.fetch_add(1, Ordering::Relaxed) > 1 {
                lines.extend(answer);
            }
            client::response().json(json!({ "data": lines }))
        })
        .with(
            "*/api/system",
            json!({
                "architecture": "amd64", "cpu_count": 2, "kernel_version": "6", "os": "linux", "version": "1.12.0",
            }),
        )
        .with("*/api/servers", json!([details]))
        .with("*/api/servers/*", details)
}

#[laravel::test]
async fn a_lagging_server_is_explained(app: Application) -> laravel::Result<()> {
    let (owner, server) = server(&["eula"]).await?;
    let http = wings(
        &server,
        "running",
        &[("purpur.yml", false), ("server.properties", false)],
        &["\u{1b}[33m[12:40:00 INFO]: TPS from last 5s, 1m, 5m, 15m: 9.0, 12.5, 18.0, 20.0\u{1b}[m"],
    );

    let check = app
        .post(format!("{}/checks", url(&server)))
        .acting_as(&owner)
        .await
        .assert_ok()
        .json();
    assert_eq!(check["reading"]["tps"], 12.5);
    assert_eq!(check["lagging"], true);
    let kinds: Vec<_> = check["causes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|cause| cause["kind"].clone())
        .collect();
    assert_eq!(kinds, ["cpu_limit", "node_busy", "memory", "distance"]);
    http.assert_sent(|request: &client::Request| {
        request.url().ends_with("/commands")
            && request.json::<serde_json::Value>().unwrap()["commands"] == json!(["tps"])
    });

    Ok(())
}

#[laravel::test]
async fn a_healthy_server_has_no_causes(app: Application) -> laravel::Result<()> {
    let (owner, server) = server(&["eula"]).await?;
    let _http = wings(
        &server,
        "running",
        &[("fabric-server-launch.jar", false)],
        &[
            "[12:40:00] [Server thread/INFO]: The game is running normally",
            "[12:40:00] [Server thread/INFO]: Target tick rate: 20.0 per second.",
            "Average time per tick: 8.4ms (Target: 50.0ms)",
        ],
    );

    app.post(format!("{}/checks", url(&server)))
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_json(json!({
            "reading": { "tps": 20.0, "tps_5m": null, "tick_ms": 8.4, "worlds": [] },
            "lagging": false,
            "causes": [],
        }));

    Ok(())
}

#[laravel::test]
async fn versions_without_a_command_are_asked_once(app: Application) -> laravel::Result<()> {
    let (owner, server) = server(&["eula"]).await?;
    let http = wings(
        &server,
        "running",
        &[],
        &["[12:40:00] [Server thread/INFO]: Unknown or incomplete command, see below for error"],
    );

    for _ in 0..2 {
        app.post(format!("{}/checks", url(&server)))
            .acting_as(&owner)
            .await
            .assert_status(422);
    }
    let commands = http
        .recorded()
        .iter()
        .filter(|(request, _)| request.url().ends_with("/commands"))
        .count();
    assert_eq!(commands, 1);

    Ok(())
}

#[laravel::test]
async fn a_stopped_server_isnt_measured(app: Application) -> laravel::Result<()> {
    let (owner, server) = server(&["eula"]).await?;
    let http = wings(&server, "offline", &[], &[]);

    app.post(format!("{}/checks", url(&server)))
        .acting_as(&owner)
        .await
        .assert_status(409);
    http.assert_sent_count(1);

    Ok(())
}

#[laravel::test]
async fn recording_is_switched_on_and_off(app: Application) -> laravel::Result<()> {
    let (owner, server) = server(&["eula"]).await?;
    let _http = wings(&server, "running", &[("logs", true)], &[]);

    app.get(url(&server))
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_json(json!({
            "record_tps": false,
            "spikes": [{ "time": "12:30:05", "behind_ms": 2345 }],
        }));
    for record in [true, true, false] {
        app.put(url(&server))
            .json(json!({ "record_tps": record }))
            .acting_as(&owner)
            .await
            .assert_no_content();
        assert_eq!(Server::find_or_fail(server.id).await?.record_tps, record);
    }
    // Setting it to what it already is isn't news.
    let events = ActivityLog::query()
        .order_by(ActivityLog::id)
        .pluck(ActivityLog::event)
        .await?;
    assert_eq!(
        events,
        ["server:performance.record", "server:performance.stop-recording"]
    );

    Ok(())
}

#[laravel::test]
async fn it_needs_a_minecraft_server_and_the_console(app: Application) -> laravel::Result<()> {
    let (owner, other_game) = server(&[]).await?;
    app.get(url(&other_game)).acting_as(&owner).await.assert_not_found();

    let (_, server) = server(&["eula"]).await?;
    let subuser = User::factory().create().await?;
    create!(Subuser {
        server_id: server.id,
        user_id: subuser.id,
        permissions: Json(vec![Permission::FileRead])
    })
    .await?;
    app.get(url(&server)).acting_as(&subuser).await.assert_forbidden();
    app.post(format!("{}/checks", url(&server)))
        .acting_as(&subuser)
        .await
        .assert_forbidden();

    Ok(())
}
