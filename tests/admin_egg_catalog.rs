use app::models::{Egg, User};
use laravel::http::client;
use laravel::testing::prelude::*;

const PAPER_URL: &str =
    "https://raw.githubusercontent.com/pterodactyl/game-eggs/main/minecraft/java/paper/egg-paper.json";

fn paper() -> serde_json::Value {
    let path = format!("{}/tests/fixtures/eggs/paper.json", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

/// The catalog's index, in the shape eggs.pterodactyl.io serves it.
fn index() -> serde_json::Value {
    json!([
        {
            "id": "games-paper",
            "name": "Paper",
            "description": "High performance Spigot fork",
            "category": "games",
            "repo": "https://github.com/pterodactyl/game-eggs",
            "filePath": "minecraft/java/paper/egg-paper.json",
            "downloadUrl": PAPER_URL,
            "lastUpdated": "2025-01-01T00:00:00+00:00",
            "hash": "ignored",
            "dockerImages": {}
        },
        {
            "id": "games-elsewhere",
            "name": "Elsewhere",
            "downloadUrl": "https://example.com/egg.json"
        }
    ])
}

#[laravel::test]
async fn the_catalog_lists_official_eggs_and_is_cached(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let http = client::fake().with("eggs.pterodactyl.io/api/eggs.json", index());

    let response = app.get("/api/v1/admin/eggs/catalog").acting_as(&admin).await;

    response.assert_ok().assert_exact_json(json!({
        "data": [{
            "id": "games-paper",
            "name": "Paper",
            "description": "High performance Spigot fork",
            "category": "games",
            "source_url": "https://eggs.pterodactyl.io/egg/games-paper",
        }]
    }));

    app.get("/api/v1/admin/eggs/catalog")
        .acting_as(&admin)
        .await
        .assert_ok();
    http.assert_sent_count(1);

    app.post("/api/v1/admin/eggs/catalog/refresh")
        .acting_as(&admin)
        .await
        .assert_no_content();
    app.get("/api/v1/admin/eggs/catalog")
        .acting_as(&admin)
        .await
        .assert_ok();
    http.assert_sent_count(2);

    Ok(())
}

#[laravel::test]
async fn a_catalog_egg_imports(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let http = client::fake()
        .with("eggs.pterodactyl.io/api/eggs.json", index())
        .with("raw.githubusercontent.com/*", paper());

    let response = app
        .post("/api/v1/admin/eggs/catalog/import")
        .acting_as(&admin)
        .json(json!({ "catalog_id": "games-paper" }))
        .await;

    response.assert_created();
    let egg: serde_json::Value = response.json();
    assert_eq!(egg["name"], "Paper");
    assert_eq!(egg["variables"].as_array().unwrap().len(), 4);
    assert_eq!(Egg::query().count().await?, 1);
    http.assert_sent(|request| request.url() == PAPER_URL);

    Ok(())
}

#[laravel::test]
async fn an_unknown_catalog_egg_is_not_found(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let http = client::fake().with("eggs.pterodactyl.io/api/eggs.json", index());

    // Listed in the index, but not on Pterodactyl's GitHub, so it was skipped.
    app.post("/api/v1/admin/eggs/catalog/import")
        .acting_as(&admin)
        .json(json!({ "catalog_id": "games-elsewhere" }))
        .await
        .assert_not_found()
        .assert_json_path(
            "message",
            json!("This egg is no longer in the Pterodactyl catalog. Refresh the catalog and try again."),
        );

    http.assert_not_sent(|request| request.url().contains("example.com"));
    assert_eq!(Egg::query().count().await?, 0);

    Ok(())
}

#[laravel::test]
async fn an_unreachable_catalog_is_a_bad_gateway(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let _http = client::fake().with("eggs.pterodactyl.io/*", client::failed_connection());

    app.get("/api/v1/admin/eggs/catalog")
        .acting_as(&admin)
        .await
        .assert_status(502)
        .assert_json_path(
            "message",
            json!("Couldn't reach the Pterodactyl egg catalog. Try again in a moment."),
        );

    Ok(())
}

#[laravel::test]
async fn failures_are_not_cached(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let _http = client::fake().with("eggs.pterodactyl.io/*", client::sequence().push(503).push(index()));

    app.get("/api/v1/admin/eggs/catalog")
        .acting_as(&admin)
        .await
        .assert_status(502);
    app.get("/api/v1/admin/eggs/catalog")
        .acting_as(&admin)
        .await
        .assert_ok();

    Ok(())
}

#[laravel::test]
async fn a_broken_catalog_egg_file_is_a_bad_gateway(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let _http = client::fake().with("eggs.pterodactyl.io/api/eggs.json", index()).with(
        "raw.githubusercontent.com/*",
        json!({ "meta": { "version": "PTDL_v9" } }),
    );

    app.post("/api/v1/admin/eggs/catalog/import")
        .acting_as(&admin)
        .json(json!({ "catalog_id": "games-paper" }))
        .await
        .assert_status(502);
    assert_eq!(Egg::query().count().await?, 0);

    Ok(())
}

#[laravel::test]
async fn only_admins_use_the_catalog(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    let http = client::fake();

    app.get("/api/v1/admin/eggs/catalog")
        .acting_as(&user)
        .await
        .assert_forbidden();
    app.post("/api/v1/admin/eggs/catalog/import")
        .acting_as(&user)
        .json(json!({ "catalog_id": "games-paper" }))
        .await
        .assert_forbidden();
    http.assert_nothing_sent();

    Ok(())
}

#[laravel::test]
async fn managed_eggs_are_listed_and_imported_offline(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let http = client::fake();
    let catalog = app.get("/api/v1/admin/eggs/catalog/managed").acting_as(&admin).await;
    catalog.assert_ok();
    let entries = catalog.json();
    for (id, icon, feature, name) in [
        (
            "managed:postgres-17",
            "postgresql",
            "managed_postgres",
            "Managed PostgreSQL 17",
        ),
        (
            "managed:mariadb-11.8",
            "mariadb",
            "managed_mariadb",
            "Managed MariaDB 11.8",
        ),
        ("managed:redis-7", "redis", "managed_redis", "Managed Redis 7"),
    ] {
        let entry = entries["data"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["id"] == id)
            .unwrap();
        assert_eq!(entry["category"], "managed");
        assert_eq!(entry["icon"], icon);
        assert!(entry["source_url"].is_null());
        app.post("/api/v1/admin/eggs/catalog/import")
            .acting_as(&admin)
            .json(json!({"catalog_id":id}))
            .await
            .assert_created()
            .assert_json_path("kind", json!("database"))
            .assert_json_path("features.0", json!(feature))
            .assert_json_path("name", json!(name));
    }
    app.post("/api/v1/admin/eggs/catalog/import")
        .acting_as(&admin)
        .json(json!({"catalog_id":"managed:unknown"}))
        .await
        .assert_not_found();
    app.get("/api/v1/admin/eggs/catalog/managed")
        .acting_as(&User::factory().create().await?)
        .await
        .assert_forbidden();
    http.assert_nothing_sent();
    Ok(())
}
