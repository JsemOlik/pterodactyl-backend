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
    for range in ["half_day", "day", "week", "month"] {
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

/// Two servers on one node, as its Wings reports them.
fn node_report(first: (&Server, &str, f64, u64), second: (&Server, &str, f64, u64)) -> serde_json::Value {
    let mut both = report(first.0, first.1, first.2, first.3, 0);
    let other = report(second.0, second.1, second.2, second.3, 0);
    both.as_array_mut().unwrap().push(other[0].clone());
    both
}

#[laravel::test]
async fn a_nodes_history_adds_up_its_servers(app: Application) -> laravel::Result<()> {
    let (owner, first) = server().await?;
    let admin = User::factory().admin().create().await?;
    let allocation = create!(Allocation::factory() { node_id: first.node_id }).await?;
    let second = create!(Server::factory() { node_id: first.node_id, allocation: &allocation }).await?;
    let url = format!("/api/v1/admin/nodes/{}/stats", first.node_id);

    record_at(
        &app,
        NOON,
        node_report((&first, "running", 50.0, 1000), (&second, "running", 150.0, 3000)),
    )
    .await?;
    let stopped = node_report((&first, "running", 100.0, 2000), (&second, "offline", 0.0, 0));
    record_at(&app, NOON + 60, stopped.clone()).await?;
    // The same minute again changes nothing.
    record_at(&app, NOON + 65, stopped).await?;
    // Wings doesn't answer, which leaves a gap.
    app.travel_to(Timestamp::from_second(NOON + 120)?);
    {
        let _http = client::fake().with("*/api/servers", client::failed_connection());
        stats::record().await?;
    }

    let hour = app
        .get(format!("{url}?range=hour"))
        .acting_as(&admin)
        .await
        .assert_ok()
        .json();
    let points = hour["points"].as_array().unwrap();
    assert_eq!(points.len(), 2);
    assert_eq!(points[0]["cpu"], 200.0);
    assert_eq!(points[0]["memory"], 4000);
    assert_eq!(points[0]["running"], 2);
    assert_eq!(points[1]["cpu"], 100.0);
    // Files stay on the disk when a server stops.
    assert_eq!(points[1]["disk"], 10_000);
    assert_eq!(points[1]["running"], 1);

    for range in ["half_day", "day", "week", "month"] {
        let points = app
            .get(format!("{url}?range={range}"))
            .acting_as(&admin)
            .await
            .assert_ok()
            .json()["points"]
            .clone();
        assert_eq!(points.as_array().unwrap().len(), 1, "{range}");
        assert_eq!(points[0]["cpu"], 150.0, "{range}");
        assert_eq!(points[0]["cpu_peak"], 200.0, "{range}");
        assert_eq!(points[0]["memory"], 3000, "{range}");
        assert_eq!(points[0]["running"], 2, "{range}");
    }

    app.get(url).acting_as(&owner).await.assert_forbidden();

    // Kept as long as a server's.
    app.travel_to(Timestamp::from_second(NOON + 40 * 86_400)?);
    stats::prune().await?;
    let left = db::query!("SELECT COUNT(*) FROM node_stats").scalar::<i64>().await?;
    assert_eq!(left, Some(0));

    Ok(())
}
