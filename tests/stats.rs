use app::models::{Allocation, Egg, Node, Server, User};
use app::stats;
use laravel::db;
use laravel::http::client;
use laravel::model::create;
use laravel::testing::prelude::*;
use laravel::time::{Timestamp, ToSpan};

/// 2026-12-21 12:00:00 UTC, the start of a quarter of an hour.
const NOON: i64 = 1_797_854_400;

async fn server() -> laravel::Result<(User, Server)> {
    let owner = User::factory().create().await?;
    let node = create!(Node::factory() { fqdn: "node.example.com" }).await?;
    let egg = Egg::factory().create().await?;
    let allocation = create!(Allocation::factory() { node: &node }).await?;
    let server = create!(Server::factory() { node: &node, egg: &egg, allocation: &allocation, owner: &owner }).await?;

    Ok((owner, server))
}

fn report(server: &Server, state: &str, cpu: f64, memory: u64, rx: u64) -> serde_json::Value {
    json!([{
        "state": state,
        "is_suspended": false,
        "utilization": {
            "memory_bytes": memory,
            "memory_limit_bytes": 1_073_741_824,
            "cpu_absolute": cpu,
            "disk_bytes": 5000,
            "network": { "rx_bytes": rx, "tx_bytes": 0 },
            "uptime": 1000,
            "state": state,
        },
        "configuration": { "uuid": server.uuid.to_string() },
    }])
}

async fn record_at(app: &Application, second: i64, report: serde_json::Value) -> laravel::Result<()> {
    app.travel_to(Timestamp::from_second(second)?);
    let _http = client::fake().with("*/api/servers", report);
    stats::record().await
}

async fn history(app: &Application, user: &User, server: &Server, range: &str) -> serde_json::Value {
    app.get(format!("/api/v1/servers/{}/stats?range={range}", server.uuid))
        .acting_as(user)
        .await
        .assert_ok()
        .json()
}

#[laravel::test]
async fn running_servers_are_recorded_every_minute(app: Application) -> laravel::Result<()> {
    let (owner, server) = server().await?;

    record_at(&app, NOON + 5, report(&server, "running", 50.0, 1000, 6000)).await?;
    record_at(&app, NOON + 65, report(&server, "running", 100.0, 3000, 12_000)).await?;
    // The same minute again changes nothing.
    record_at(&app, NOON + 70, report(&server, "running", 900.0, 9000, 90_000)).await?;
    // Restarted, so the network total starts over.
    record_at(&app, NOON + 125, report(&server, "starting", 30.0, 2000, 10)).await?;
    record_at(&app, NOON + 185, report(&server, "offline", 0.0, 0, 0)).await?;

    let hour = history(&app, &owner, &server, "hour").await;
    assert_eq!(hour["step"], 60);
    let points = hour["points"].as_array().unwrap();
    assert_eq!(points.len(), 3);
    assert_eq!(points[0]["at"], "2026-12-21T12:00:00Z");
    assert_eq!(points[0]["rx"], 0.0);
    assert_eq!(points[1]["cpu"], 100.0);
    assert_eq!(points[1]["rx"], 100.0);
    assert_eq!(points[2]["rx"], 0.0);
    assert_eq!(points[0]["players"], json!(null));

    // Which is all in the last quarter of an hour too, until it's over.
    assert_eq!(
        history(&app, &owner, &server, "quarter_hour").await["points"],
        hour["points"]
    );
    app.travel_to(Timestamp::from_second(NOON + 16 * 60 + 30)?);
    let quarter = history(&app, &owner, &server, "quarter_hour").await;
    assert_eq!(quarter["step"], 60);
    assert_eq!(quarter["points"].as_array().unwrap().len(), 1);

    // The longer ranges average the same minutes and keep the peaks.
    for range in ["day", "week", "month"] {
        let points = history(&app, &owner, &server, range).await["points"].clone();
        assert_eq!(points.as_array().unwrap().len(), 1, "{range}");
        assert_eq!(points[0]["cpu"], 60.0, "{range}");
        assert_eq!(points[0]["cpu_peak"], 100.0, "{range}");
        assert_eq!(points[0]["memory"], 2000, "{range}");
        assert_eq!(points[0]["memory_peak"], 3000, "{range}");
        assert_eq!(points[0]["disk"], 5000, "{range}");
    }

    Ok(())
}

#[laravel::test]
async fn an_unreachable_node_doesnt_stop_the_others(app: Application) -> laravel::Result<()> {
    let (owner, server) = server().await?;
    create!(Node::factory() { fqdn: "down.example.com" }).await?;
    app.travel_to(Timestamp::from_second(NOON)?);
    let http = client::fake()
        .with("*down.example.com*", client::failed_connection())
        .with("*/api/servers", report(&server, "running", 5.0, 1, 1));

    stats::record().await?;

    http.assert_sent_count(2);
    let points = history(&app, &owner, &server, "hour").await["points"].clone();
    assert_eq!(points.as_array().unwrap().len(), 1);

    // Someone else's history isn't there at all.
    let stranger = User::factory().create().await?;
    app.get(format!("/api/v1/servers/{}/stats", server.uuid))
        .acting_as(&stranger)
        .await
        .assert_not_found();

    Ok(())
}

#[laravel::test]
async fn old_stats_are_deleted(app: Application) -> laravel::Result<()> {
    let (_, server) = server().await?;
    record_at(&app, NOON, report(&server, "running", 50.0, 1000, 0)).await?;
    let count = async || db::query!("SELECT COUNT(*) FROM server_stats").scalar::<i64>().await;
    assert_eq!(count().await?, Some(2));

    app.travel(49.hours());
    stats::prune().await?;
    assert_eq!(count().await?, Some(1));

    app.travel((31 * 24).hours());
    stats::prune().await?;
    assert_eq!(count().await?, Some(0));

    Ok(())
}
