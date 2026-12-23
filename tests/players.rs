use std::sync::atomic::{AtomicUsize, Ordering};

use app::minecraft::{PlayerCount, Status};
use app::models::{ActivityLog, Allocation, Egg, Node, Server, Subuser, User};
use app::permissions::Permission;
use app::{player_history, stats};
use laravel::db::Json;
use laravel::http::client;
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use laravel::time::Timestamp;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn varint(mut value: u32) -> Vec<u8> {
    let mut bytes = Vec::new();
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        if value == 0 {
            bytes.push(byte);
            return bytes;
        }
        bytes.push(byte | 0x80);
    }
}

async fn read_varint(stream: &mut tokio::net::TcpStream) -> u32 {
    let mut value = 0;
    for shift in (0..35).step_by(7) {
        let byte = stream.read_u8().await.unwrap();
        value |= u32::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            break;
        }
    }
    value
}

/// A stand-in Minecraft server on a free local port that answers one server list ping with `status`.
async fn fake_minecraft(status: serde_json::Value) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        // The handshake must ask for the status, the next state, which is its last byte.
        let length = read_varint(&mut stream).await as usize;
        let mut handshake = vec![0; length];
        stream.read_exact(&mut handshake).await.unwrap();
        assert_eq!(handshake.first(), Some(&0x00));
        assert_eq!(handshake.last(), Some(&0x01));
        // Then the empty status request.
        let mut request = [0; 2];
        stream.read_exact(&mut request).await.unwrap();
        assert_eq!(request, [0x01, 0x00]);

        let json = status.to_string();
        let mut body = varint(0x00);
        body.extend(varint(json.len() as u32));
        body.extend(json.as_bytes());
        let mut packet = varint(body.len() as u32);
        packet.extend(body);
        stream.write_all(&packet).await.unwrap();
    });
    port
}

/// A server on 127.0.0.1:`port` whose egg has `features`.
async fn server_on(port: u16, features: &[&str]) -> laravel::Result<(User, Server)> {
    let owner = User::factory().create().await?;
    let node = create!(Node::factory() { fqdn: "node.example.com" }).await?;
    let egg = create!(Egg::factory() {
        features: Json(features.iter().map(|feature| (*feature).to_owned()).collect::<Vec<_>>()),
    })
    .await?;
    let allocation = create!(Allocation::factory() {
        node: &node,
        ip: "127.0.0.1".parse::<std::net::IpAddr>().unwrap(),
        port: i32::from(port),
    })
    .await?;
    let server = create!(Server::factory() { node: &node, egg: &egg, allocation: &allocation, owner: &owner }).await?;

    Ok((owner, server))
}

fn url(server: &Server) -> String {
    format!("/api/v1/servers/{}/players", server.uuid)
}

#[laravel::test]
async fn minecraft_servers_report_their_players(app: Application) -> laravel::Result<()> {
    let port = fake_minecraft(json!({
        "version": { "name": "Paper 1.21.4", "protocol": 769 },
        "players": { "max": 20, "online": 3, "sample": [] },
        "description": { "text": "A Minecraft Server" },
    }))
    .await;
    let (owner, server) = server_on(port, &["eula", "java_version"]).await?;

    app.get(url(&server))
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_json(json!({ "online": 3, "max": 20 }));
    // Asked again within 15 seconds, the panel answers without pinging (the fake only answers once).
    app.get(url(&server))
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_json(json!({ "online": 3, "max": 20 }));

    Ok(())
}

#[laravel::test]
async fn servers_that_dont_answer_are_reported(app: Application) -> laravel::Result<()> {
    // Bind and drop a listener, so nothing answers on that port.
    let port = TcpListener::bind("127.0.0.1:0").await?.local_addr()?.port();
    let (owner, server) = server_on(port, &["eula"]).await?;

    app.get(url(&server)).acting_as(&owner).await.assert_status(502);

    Ok(())
}

#[laravel::test]
async fn only_minecraft_servers_have_players(app: Application) -> laravel::Result<()> {
    let (owner, server) = server_on(27015, &[]).await?;
    let stranger = User::factory().create().await?;

    app.get(url(&server)).acting_as(&owner).await.assert_not_found();
    app.get(url(&server)).acting_as(&stranger).await.assert_not_found();

    Ok(())
}

/// Wings with these files in the server's root.
fn fake_files(files: &'static [(&'static str, &'static str)]) -> client::HttpFake {
    let entries: Vec<_> = files
        .iter()
        .map(|(name, _)| {
            json!({
                "name": name, "created": "", "modified": "", "mode": "-rw-r--r--", "mode_bits": "644", "size": 1,
                "directory": false, "file": true, "symlink": false, "mime": "text/plain",
            })
        })
        .collect();
    client::fake()
        .with("*/files/list-directory*", json!(entries))
        .with("*/files/contents*", |request: &client::Request| {
            let contents = files
                .iter()
                .find(|(name, _)| {
                    request.url().ends_with(&format!("%2F{name}")) || request.url().ends_with(&format!("/{name}"))
                })
                .map(|(_, contents)| *contents);
            client::response().body(contents.unwrap_or_default())
        })
        .with("*/commands", 204)
}

#[laravel::test]
async fn the_games_lists_are_read_from_its_files(app: Application) -> laravel::Result<()> {
    let port = fake_minecraft(json!({
        "players": { "max": 20, "online": 4, "sample": [
            { "name": "steve", "id": "00000000-0000-0000-0000-000000000001" },
            { "name": "Alex", "id": "00000000-0000-0000-0000-000000000002" },
            { "name": "Anonymous Player", "id": "00000000-0000-0000-0000-000000000000" },
        ] },
    }))
    .await;
    let (owner, server) = server_on(port, &["eula"]).await?;
    let _http = fake_files(&[
        ("server.properties", "motd=white-list=false\nwhite-list=true\n"),
        (
            "whitelist.json",
            r#"[{"uuid":"069a79f4-44e9-4726-a5be-fca90e38aaf5","name":"Notch"}]"#,
        ),
        (
            "ops.json",
            r#"[{"uuid":"069a79f4-44e9-4726-a5be-fca90e38aaf5","name":"Notch","level":4,"bypassesPlayerLimit":false},{"broken":1}]"#,
        ),
        (
            "banned-players.json",
            r#"[{"uuid":"069a79f4-44e9-4726-a5be-fca90e38aaf6","name":"Griefer","created":"2026-12-20 10:00:00 +0000","source":"Server","expires":"forever","reason":"No"}]"#,
        ),
        ("usercache.json", "not finished ["),
    ]);

    let lists = app
        .get(format!("{}/lists", url(&server)))
        .acting_as(&owner)
        .await
        .assert_ok()
        .json();

    assert_eq!(
        lists["online"],
        json!({ "online": 4, "max": 20, "names": ["Alex", "steve"] })
    );
    assert_eq!(lists["whitelist_enabled"], true);
    assert_eq!(lists["whitelist"][0]["name"], "Notch");
    assert_eq!(lists["operators"].as_array().unwrap().len(), 1);
    assert_eq!(lists["operators"][0]["level"], 4);
    assert_eq!(lists["banned"][0]["reason"], "No");
    assert_eq!(lists["known"], json!([]));

    Ok(())
}

#[laravel::test]
async fn a_new_or_stopped_server_has_empty_lists(app: Application) -> laravel::Result<()> {
    let port = TcpListener::bind("127.0.0.1:0").await?.local_addr()?.port();
    let (owner, server) = server_on(port, &["eula"]).await?;
    let http = fake_files(&[]);

    app.get(format!("{}/lists", url(&server)))
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_json(json!({
            "online": null, "whitelist_enabled": false,
            "whitelist": [], "operators": [], "banned": [], "known": [],
        }));
    http.assert_sent_count(1);

    Ok(())
}

#[laravel::test]
async fn players_are_managed_through_the_console(app: Application) -> laravel::Result<()> {
    let (owner, server) = server_on(25565, &["eula"]).await?;
    let http = fake_files(&[]);
    let act = async |user: &User, body: serde_json::Value| {
        app.post(format!("{}/actions", url(&server)))
            .acting_as(user)
            .json(body)
            .await
    };

    for (body, command) in [
        (json!({ "action": "kick", "player": "Steve" }), "kick Steve"),
        (
            json!({ "action": "ban", "player": " Steve ", "reason": "Too\nop Steve\r loud " }),
            "ban Steve Too op Steve loud",
        ),
        (
            json!({ "action": "unban", "player": "Steve", "reason": "ignored" }),
            "pardon Steve",
        ),
        (
            json!({ "action": "whitelist_add", "player": ".Bedrock" }),
            "whitelist add .Bedrock",
        ),
        (json!({ "action": "whitelist_on", "player": "ignored" }), "whitelist on"),
    ] {
        act(&owner, body).await.assert_no_content();
        http.assert_sent(|request| {
            request.url().ends_with("/commands") && request.data()["commands"] == json!([command])
        });
    }
    let logged = ActivityLog::query().order_by(ActivityLog::id).get().await?;
    assert_eq!(logged[1].event, "server:player.ban");
    assert_eq!(
        logged[1].properties,
        json!({ "player": "Steve", "reason": "Too op Steve loud" })
    );
    assert_eq!(logged[4].properties, json!({}));

    for player in [json!(null), json!("@a"), json!("Steve\nstop"), json!("two words")] {
        act(&owner, json!({ "action": "op", "player": player }))
            .await
            .assert_unprocessable();
    }

    // It's the console, so it takes the console's permission.
    let helper = User::factory().create().await?;
    create!(Subuser {
        user_id: helper.id,
        server_id: server.id,
        permissions: Json(vec![Permission::FileRead]),
    })
    .await?;
    act(&helper, json!({ "action": "op", "player": "Steve" }))
        .await
        .assert_forbidden();
    app.get(format!("{}/lists", url(&server)))
        .acting_as(&helper)
        .await
        .assert_forbidden();
    http.assert_sent_count(5);

    Ok(())
}

#[laravel::test]
async fn a_stopped_server_takes_no_commands(app: Application) -> laravel::Result<()> {
    let (owner, server) = server_on(25565, &["eula"]).await?;

    for (status, message) in [
        (502, "The server has to be running to take commands."),
        // What Wings answers for a server that was never started.
        (500, "Wings couldn't run the command. Check that the server is running."),
    ] {
        let _http = client::fake().with("*/commands", status);
        let refused = app
            .post(format!("{}/actions", url(&server)))
            .acting_as(&owner)
            .json(json!({ "action": "op", "player": "Steve" }))
            .await
            .assert_status(502)
            .json();
        assert_eq!(refused["message"], message);
    }
    assert_eq!(ActivityLog::query().get().await?.len(), 0);

    Ok(())
}

/// 2026-12-23 12:00:00 UTC.
const NOON: i64 = 1_798_027_200;

fn minute(minute: i64) -> Timestamp {
    Timestamp::from_second(NOON + minute * 60).unwrap()
}

/// The server names these players, out of `online`.
async fn seen(server: &Server, at: i64, online: u32, names: &[&str]) -> laravel::Result<()> {
    let status = Status {
        count: PlayerCount { online, max: 20 },
        names: names.iter().map(|name| (*name).to_owned()).collect(),
    };
    player_history::record(&[(server.id, status)], minute(at)).await
}

#[laravel::test]
async fn visits_are_kept_as_a_history(app: Application) -> laravel::Result<()> {
    let (owner, server) = server_on(25565, &["eula"]).await?;
    let (_, other) = server_on(25566, &["eula"]).await?;
    let history = async |range: &str| {
        app.get(format!("{}/history?range={range}", url(&server)))
            .acting_as(&owner)
            .await
            .assert_ok()
            .json()
    };

    // Long ago, for the first time.
    seen(&server, -3 * 24 * 60, 1, &["Alex"]).await?;
    seen(&other, 0, 1, &["Griefer"]).await?;
    seen(&server, 0, 2, &["Alex", "steve"]).await?;
    seen(&server, 1, 1, &["steve"]).await?;
    // The same minute again changes nothing, and a missed one doesn't end the visit.
    seen(&server, 1, 1, &["steve"]).await?;
    seen(&server, 3, 2, &["Alex", "steve"]).await?;
    // Gone for longer, and back.
    seen(&server, 10, 1, &["steve"]).await?;

    app.travel_to(minute(11));
    let day = history("day").await;
    assert_eq!(day["total"], 2);
    let (steve, alex) = (&day["players"][0], &day["players"][1]);
    assert_eq!(steve["name"], "steve");
    assert_eq!(steve["online"], true);
    assert_eq!(steve["visits_count"], 2);
    // Four minutes and one more.
    assert_eq!(steve["seconds"], 5 * 60);
    assert_eq!(
        steve["visits"],
        json!([
            { "from": "2026-12-23T12:10:00Z", "to": "2026-12-23T12:11:00Z" },
            { "from": "2026-12-23T12:00:00Z", "to": "2026-12-23T12:04:00Z" },
        ])
    );
    assert_eq!(alex["name"], "Alex");
    assert_eq!(alex["online"], false);
    assert_eq!(alex["visits_count"], 1);
    assert_eq!(alex["first_seen"], "2026-12-20T12:00:00Z");
    assert_eq!(history("week").await["players"][1]["visits_count"], 2);

    let stranger = User::factory().create().await?;
    let subuser = User::factory().create().await?;
    create!(Subuser {
        server_id: server.id,
        user_id: subuser.id,
        permissions: Json(vec![Permission::WebsocketConnect])
    })
    .await?;
    let path = format!("{}/history", url(&server));
    app.get(&path).acting_as(&stranger).await.assert_not_found();
    app.get(&path).acting_as(&subuser).await.assert_forbidden();

    app.travel_to(minute(366 * 24 * 60));
    player_history::prune().await?;
    assert_eq!(history("year").await["total"], 0);

    Ok(())
}

#[laravel::test]
async fn players_the_game_leaves_out_are_still_there(app: Application) -> laravel::Result<()> {
    let (owner, server) = server_on(25565, &["eula"]).await?;

    // With more players than it names, it picks others each time.
    seen(&server, 0, 13, &["Alex", "steve"]).await?;
    seen(&server, 10, 13, &["Alex"]).await?;
    seen(&server, 14, 13, &["steve"]).await?;

    app.travel_to(minute(15));
    let history = app
        .get(format!("{}/history?range=day", url(&server)))
        .acting_as(&owner)
        .await
        .assert_ok()
        .json();
    assert_eq!(history["players"][0]["name"], "steve");
    assert_eq!(history["players"][0]["visits_count"], 1);

    Ok(())
}

#[laravel::test]
async fn recording_notes_the_players_and_the_tps(app: Application) -> laravel::Result<()> {
    let status = json!({ "players": { "max": 20, "online": 1, "sample": [{ "name": "steve" }] } });
    let port = fake_minecraft(status).await;
    let (owner, mut server) = server_on(port, &["eula"]).await?;
    update!(server { record_tps: true }).await?;
    app.travel_to(minute(0));
    {
        let logs = AtomicUsize::new(0);
        let _http = client::fake()
            .with(
                "*/files/list-directory*",
                json!([{
                    "name": "spigot.yml", "created": "", "modified": "", "mode": "-rw-r--r--", "mode_bits": "644",
                    "size": 1, "directory": false, "file": true, "symlink": false, "mime": "text/plain",
                }]),
            )
            .with("*/commands", 204)
            .with("*/logs", move |_: &client::Request| {
                let lines: &[&str] = if logs.fetch_add(1, Ordering::Relaxed) == 0 {
                    &["Done!"]
                } else {
                    &["Done!", "TPS from last 1m, 5m, 15m: 20.0, 17.5, 20.0"]
                };
                client::response().json(json!({ "data": lines }))
            })
            .with(
                "*/api/servers",
                json!([{
                    "state": "running", "is_suspended": false, "utilization": {},
                    "configuration": { "uuid": server.uuid.to_string() },
                }]),
            );
        stats::record().await?;
    }

    let point = &app
        .get(format!("/api/v1/servers/{}/stats?range=hour", server.uuid))
        .acting_as(&owner)
        .await
        .assert_ok()
        .json()["points"][0];
    assert_eq!(point["players"], 1);
    assert_eq!(point["tps"], 17.5);
    app.get(format!("{}/history", url(&server)))
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_json_path("players.0.name", "steve");

    Ok(())
}
