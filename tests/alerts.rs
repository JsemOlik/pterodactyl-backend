use app::alerts::AlertSettings;
use app::mail::{AlertEmail, Branded};
use app::models::{Allocation, Backup, Node, Server, ServerTransfer, User};
use app::stats;
use laravel::db::Json;
use laravel::http::client;
use laravel::mail;
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use laravel::time::Timestamp;

/// 2026-12-21 12:00:00 UTC.
const NOON: i64 = 1_797_854_400;

struct Setup {
    owner: User,
    node: Node,
    server: Server,
}

async fn setup() -> laravel::Result<Setup> {
    let owner = User::factory().create().await?;
    let node = create!(Node::factory() { name: "Frankfurt", fqdn: "node.example.com" }).await?;
    let allocation = create!(Allocation::factory() { node: &node }).await?;
    // 1000 MiB of disk.
    let server = create!(Server::factory() {
        name: "Survival",
        node: &node,
        allocation: &allocation,
        owner: &owner,
        disk: 1000u64,
        installed_at: Some(Timestamp::from_second(NOON - 86_400)?),
    })
    .await?;

    Ok(Setup { owner, node, server })
}

fn report(server: &Server, state: &str, uptime: i64, disk_mib: i64) -> serde_json::Value {
    json!([{
        "state": state, "is_suspended": false,
        "utilization": { "disk_bytes": disk_mib * 1024 * 1024, "uptime": uptime },
        "configuration": { "uuid": server.uuid.to_string() },
    }])
}

/// Runs the scheduler's check that many minutes after noon.
async fn check(app: &Application, minute: i64, report: serde_json::Value) -> laravel::Result<()> {
    app.travel_to(Timestamp::from_second(NOON + minute * 60)?);
    let _http = client::fake().with("*/api/servers", report);
    stats::record().await
}

fn subjects(mail: &mail::MailFake) -> Vec<String> {
    mail.queued::<Branded<AlertEmail>>()
        .iter()
        .map(|email| email.mailable().mail.subject.clone())
        .collect()
}

#[laravel::test]
async fn a_crash_is_emailed_once(app: Application) -> laravel::Result<()> {
    let mail = mail::fake();
    let Setup { owner, server, .. } = setup().await?;

    check(&app, 0, report(&server, "running", 60_000, 1)).await?;
    for minute in 1..=2 {
        check(&app, minute, report(&server, "offline", 0, 1)).await?;
        assert!(subjects(&mail).is_empty());
    }
    for minute in 3..=6 {
        check(&app, minute, report(&server, "offline", 0, 1)).await?;
    }
    assert_eq!(subjects(&mail), ["Survival stopped"]);
    let emails = mail.queued::<Branded<AlertEmail>>();
    assert!(emails[0].has_to(&owner.email));
    assert_eq!(
        emails[0].mailable().mail.url,
        format!("http://localhost:3000/server/{}", server.short_id)
    );
    let html = emails[0].html().unwrap();
    for text in ["probably crashed", "Open console", "http://localhost:3000/account"] {
        assert!(html.contains(text), "{text} isn't in {html}");
    }

    // Started again and crashing over and over: quiet for an hour, then once more. Wings starts it again within the
    // minute, so only the uptime shows it.
    for minute in 7..=70 {
        check(&app, minute, report(&server, "running", 1000 * (100 - minute), 1)).await?;
    }
    assert_eq!(subjects(&mail), ["Survival stopped", "Survival restarted by itself"]);

    Ok(())
}

#[laravel::test]
async fn stopping_a_server_on_purpose_sends_nothing(app: Application) -> laravel::Result<()> {
    let mail = mail::fake();
    let Setup { owner, node, server } = setup().await?;
    check(&app, 0, report(&server, "running", 60_000, 1)).await?;

    {
        let _http = client::fake().with("*/power", 204);
        app.post(format!("/api/v1/servers/{}/power", server.uuid))
            .acting_as(&owner)
            .json(json!({ "signal": "restart" }))
            .await
            .assert_no_content();
    }
    check(&app, 1, report(&server, "running", 5000, 1)).await?;
    for minute in 2..=20 {
        check(&app, minute, report(&server, "running", 60_000 * minute, 1)).await?;
    }

    // Typed into the console, which Wings only reports after the server is gone.
    check(&app, 21, report(&server, "offline", 0, 1)).await?;
    app.post("/api/remote/activity")
        .header(
            "authorization",
            format!("Bearer {}.{}", node.daemon_token_id, node.daemon_token.as_str()),
        )
        .json(json!({ "data": [{
            "user": owner.uuid, "server": server.uuid, "event": "server:console.command",
            "metadata": { "command": "stop" }, "ip": "127.0.0.1",
            "timestamp": Timestamp::from_second(NOON + 20 * 60 + 30)?.to_string(),
        }] }))
        .await
        .assert_no_content();
    for minute in 22..=26 {
        check(&app, minute, report(&server, "offline", 0, 1)).await?;
    }
    assert!(subjects(&mail).is_empty(), "{:?}", subjects(&mail));

    Ok(())
}

#[laravel::test]
async fn reinstalling_and_moving_a_server_isnt_a_crash(app: Application) -> laravel::Result<()> {
    let mail = mail::fake();
    let Setup { node, mut server, .. } = setup().await?;
    check(&app, 0, report(&server, "running", 60_000, 1)).await?;
    update!(server {
        installed_at: Some(Timestamp::from_second(NOON + 30)?)
    })
    .await?;
    for minute in 1..=4 {
        check(&app, minute, report(&server, "offline", 0, 1)).await?;
    }

    for minute in 30..=32 {
        check(&app, minute, report(&server, "running", 60_000 * minute, 1)).await?;
    }
    let other = create!(Allocation::factory() { node: &node }).await?;
    create!(ServerTransfer {
        server_id: server.id,
        old_node_id: node.id,
        new_node_id: node.id,
        old_allocation_id: server.allocation_id,
        new_allocation_id: other.id,
        successful: None,
    })
    .await?;
    for minute in 33..=40 {
        check(&app, minute, report(&server, "offline", 0, 1)).await?;
    }
    assert!(subjects(&mail).is_empty(), "{:?}", subjects(&mail));

    Ok(())
}

#[laravel::test]
async fn a_full_disk_is_emailed_until_theres_room(app: Application) -> laravel::Result<()> {
    let mail = mail::fake();
    let Setup { server, .. } = setup().await?;

    for (minute, disk) in [(0, 890), (1, 905), (2, 950), (3, 850), (4, 905), (5, 700), (6, 910)] {
        check(&app, minute, report(&server, "running", 60_000 * (minute + 1), disk)).await?;
    }
    let subject = "Survival is almost out of disk space";
    assert_eq!(subjects(&mail), [subject, subject]);

    Ok(())
}

#[laravel::test]
async fn admins_hear_about_nodes_that_go_and_come_back(app: Application) -> laravel::Result<()> {
    let mail = mail::fake();
    let Setup { server, .. } = setup().await?;
    let admin = User::factory().admin().create().await?;
    create!(User::factory().admin() {
        alerts: Some(Json(AlertSettings { node_offline: false, ..AlertSettings::default() })),
    })
    .await?;

    check(&app, 0, report(&server, "running", 60_000, 1)).await?;
    for minute in 1..=6 {
        app.travel_to(Timestamp::from_second(NOON + minute * 60)?);
        let _http = client::fake().with("*/api/servers", client::failed_connection());
        stats::record().await?;
        assert_eq!(subjects(&mail).len(), usize::from(minute >= 4), "{minute}");
    }
    // The machine restarted, so the server did too. That's not a crash of its own.
    for minute in 7..=11 {
        check(&app, minute, report(&server, "running", 1000 * minute, 1)).await?;
    }
    assert_eq!(
        subjects(&mail),
        ["Node Frankfurt isn't answering", "Node Frankfurt is back"]
    );
    assert!(
        mail.queued::<Branded<AlertEmail>>()
            .iter()
            .all(|email| email.has_to(&admin.email))
    );

    Ok(())
}

#[laravel::test]
async fn failed_backups_are_emailed_to_those_who_want_it(app: Application) -> laravel::Result<()> {
    let mail = mail::fake();
    let Setup { owner, node, server } = setup().await?;
    let fail = async || {
        let backup = create!(Backup::factory() { server: &server, completed_at: None }).await?;
        app.post(format!("/api/remote/backups/{}", backup.uuid))
            .header(
                "authorization",
                format!("Bearer {}.{}", node.daemon_token_id, node.daemon_token.as_str()),
            )
            .json(json!({ "successful": false }))
            .await
            .assert_no_content();
        Ok::<_, laravel::Error>(())
    };

    fail().await?;
    assert_eq!(subjects(&mail), ["A backup of Survival failed"]);

    let url = "/api/v1/account/alerts";
    let everything = json!({ "server_stopped": true, "disk_full": true, "backup_failed": true, "node_offline": true });
    app.get(url).acting_as(&owner).await.assert_ok().assert_json(everything);
    app.put(url)
        .acting_as(&owner)
        .json(json!({ "server_stopped": true, "disk_full": true, "backup_failed": false, "node_offline": true }))
        .await
        .assert_ok();
    let owner = User::find_or_fail(owner.id).await?;
    app.get(url)
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_json_path("backup_failed", json!(false));

    fail().await?;
    assert_eq!(subjects(&mail).len(), 1);

    Ok(())
}
