use app::mail::{AlertEmail, Branded};
use app::models::{Allocation, Egg, Node, Server, Subuser, User};
use app::permissions::Permission;
use app::stats;
use laravel::db::Json;
use laravel::http::client::{self, Request};
use laravel::mail;
use laravel::model::create;
use laravel::testing::prelude::*;
use laravel::time::Timestamp;

/// 2026-12-21 12:00:00 UTC.
const NOON: i64 = 1_797_854_400;

const REPORT: &str = "---- Minecraft Crash Report ----\nDescription: Exception in server tick loop\n\n\
                      java.lang.OutOfMemoryError: Java heap space\n\tat net.minecraft.Thing(Thing.java:1)";

struct Setup {
    owner: User,
    server: Server,
}

async fn setup() -> laravel::Result<Setup> {
    let owner = User::factory().create().await?;
    let node = create!(Node::factory() { fqdn: "node.example.com" }).await?;
    let egg = create!(Egg::factory() { features: Json(vec!["eula".to_owned()]) }).await?;
    let allocation = create!(Allocation::factory() { node: &node }).await?;
    let server = create!(Server::factory() {
        name: "Survival",
        node: &node,
        egg: &egg,
        allocation: &allocation,
        owner: &owner,
        installed_at: Some(Timestamp::from_second(NOON - 86_400)?),
    })
    .await?;

    Ok(Setup { owner, server })
}

/// A file, how many minutes after noon it was written, and what's in it.
type File = (&'static str, i64, &'static str);

/// Wings with these files on the server's disk, and these last lines in its console.
fn wings(
    server: &Server,
    state: &'static str,
    files: &'static [File],
    console: &'static [&'static str],
) -> client::HttpFake {
    let listing = move |request: &Request| {
        let folder = request.url().split("directory=").nth(1).unwrap().replace("%2F", "/");
        let folder = folder.trim_matches('/').to_owned();
        let mut entries: Vec<serde_json::Value> = Vec::new();
        for (path, minute, _) in files {
            let (parent, name) = path.rsplit_once('/').unwrap_or(("", path));
            let entry = |name: &str, directory: bool| {
                json!({
                    "name": name, "created": "2026-12-01T10:00:00Z",
                    "modified": Timestamp::from_second(NOON + minute * 60).unwrap().to_string(),
                    "mode": "x", "mode_bits": "644", "size": 10, "directory": directory, "file": !directory,
                    "symlink": false, "mime": "x",
                })
            };
            if parent == folder {
                entries.push(entry(name, false));
            } else if folder.is_empty() {
                entries.push(entry(parent, true));
            }
        }
        if entries.is_empty() && !folder.is_empty() {
            return client::response().status(500).json(json!({ "error": "unexpected" }));
        }
        client::response().json(json!(entries))
    };
    let contents = move |request: &Request| {
        let file = request.url().split("file=").nth(1).unwrap().replace("%2F", "/");
        let found = files.iter().find(|(path, ..)| *path == file.trim_matches('/')).unwrap();
        client::response().body(found.2)
    };
    let utilization = json!({ "uptime": if state == "offline" { 0 } else { 60_000 } });
    let details = json!({ "state": state, "is_suspended": false, "utilization": utilization });
    let mut listed = details.clone();
    listed["configuration"] = json!({ "uuid": server.uuid.to_string() });

    client::fake()
        .with("*/files/list-directory*", listing)
        .with("*/files/contents*", contents)
        .with("*/logs", json!({ "data": console }))
        .with(&format!("*/api/servers/{}", server.uuid), details)
        .with("*/api/servers", json!([listed]))
}

async fn crash(app: &Application, setup: &Setup) -> serde_json::Value {
    app.travel_to(Timestamp::from_second(NOON + 5 * 60).unwrap());
    app.get(format!("/api/v1/servers/{}/crash", setup.server.uuid))
        .acting_as(&setup.owner)
        .await
        .assert_ok()
        .json()
}

#[laravel::test]
async fn a_crash_report_is_explained(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let files: &[File] = &[
        (
            "crash-reports/crash-2026-12-20_12.00.00-server.txt",
            -1440,
            "Description: Watching Server",
        ),
        ("crash-reports/crash-2026-12-21_12.00.00-server.txt", 0, REPORT),
        (
            "logs/latest.log",
            0,
            "This crash report has been saved to: x\nStopping server",
        ),
    ];

    // Also when Wings has started it again since.
    for state in ["offline", "running"] {
        let _http = wings(&setup.server, state, files, &["Loading libraries"]);
        let crash = crash(&app, &setup).await;
        assert_eq!(crash["kind"], "out_of_memory", "{state}");
        assert_eq!(crash["evidence"], "java.lang.OutOfMemoryError: Java heap space");
        assert_eq!(crash["file"], "/crash-reports/crash-2026-12-21_12.00.00-server.txt");
        assert_eq!(crash["at"], "2026-12-21T12:00:00Z");
    }

    Ok(())
}

#[laravel::test]
async fn a_server_that_cant_start_is_explained_from_its_console(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    // The last run that got as far as writing a log was fine.
    let _http = wings(
        &setup.server,
        "offline",
        &[("logs/latest.log", -3000, "Stopping server")],
        &[
            "\u{1b}[1m$ java -jar server.jar",
            "Error: Unable to access jarfile server.jar",
        ],
    );

    let crash = crash(&app, &setup).await;
    assert_eq!(crash["kind"], "missing_jar");
    assert_eq!(crash["file"], json!(null));

    Ok(())
}

#[laravel::test]
async fn servers_that_are_fine_have_no_crash(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let stopped: &[File] = &[
        ("crash-reports/crash-2026-12-18_12.00.00-server.txt", -4320, REPORT),
        (
            "logs/latest.log",
            0,
            "[ERROR]: java.lang.OutOfMemoryError: caught by a plugin\nStopping server",
        ),
    ];
    let quiet: &[File] = &[("logs/latest.log", 0, "Steve joined the game")];
    for (state, files) in [
        ("offline", stopped),
        ("running", stopped),
        ("offline", quiet),
        ("offline", &[]),
    ] {
        let _http = wings(&setup.server, state, files, &[]);
        assert_eq!(crash(&app, &setup).await, json!(null));
    }

    Ok(())
}

#[laravel::test]
async fn crashes_need_a_minecraft_server_and_access_to_its_files(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let _http = wings(&setup.server, "offline", &[], &[]);
    let helper = User::factory().create().await?;
    create!(Subuser {
        user_id: helper.id,
        server_id: setup.server.id,
        permissions: Json(vec![Permission::FileRead]),
    })
    .await?;
    app.get(format!("/api/v1/servers/{}/crash", setup.server.uuid))
        .acting_as(&helper)
        .await
        .assert_forbidden();

    let other = create!(Server::factory() { owner: &setup.owner }).await?;
    app.get(format!("/api/v1/servers/{}/crash", other.uuid))
        .acting_as(&setup.owner)
        .await
        .assert_not_found();

    Ok(())
}

/// Runs the scheduler's check every minute: up at first, then as `after` says. Returns the email it sent.
async fn email_after(app: &Application, setup: &Setup, files: &'static [File]) -> laravel::Result<String> {
    let mail = mail::fake();
    for minute in 0..=4 {
        app.travel_to(Timestamp::from_second(NOON + minute * 60)?);
        let state = if minute == 0 { "running" } else { "offline" };
        let _http = wings(&setup.server, state, files, &[]);
        stats::record().await?;
    }
    let emails = mail.queued::<Branded<AlertEmail>>();
    assert_eq!(emails.len(), 1);

    Ok(emails[0].html().unwrap().to_owned())
}

#[laravel::test]
async fn the_email_about_a_crash_says_why(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let html = email_after(
        &app,
        &setup,
        &[
            ("crash-reports/crash-2026-12-21_12.00.40-server.txt", 1, REPORT),
            ("logs/latest.log", 1, "This crash report has been saved to: x"),
        ],
    )
    .await?;
    assert!(html.contains("ran out of memory"), "{html}");

    Ok(())
}

#[laravel::test]
async fn a_server_that_was_cut_off_was_probably_out_of_memory(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    // Nobody had said anything for an hour.
    let files: &[File] = &[("logs/latest.log", -60, "Steve joined the game")];
    let html = email_after(&app, &setup, files).await?;
    assert!(html.contains("memory limit"), "{html}");

    // And the server's page says the same.
    let _http = wings(&setup.server, "offline", files, &[]);
    assert_eq!(crash(&app, &setup).await["kind"], "killed");

    Ok(())
}
