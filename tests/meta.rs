use laravel::testing::prelude::*;

#[laravel::test]
async fn meta_describes_the_panel(app: Application) {
    app.get("/api/v1/meta")
        .await
        .assert_ok()
        .assert_json(json!({ "name": "Pterodactyl", "default_theme": "system", "version": env!("CARGO_PKG_VERSION") }));
}

#[laravel::test]
async fn unknown_api_routes_answer_with_json(app: Application) {
    app.get("/api/v1/does-not-exist")
        .await
        .assert_not_found()
        .assert_json(json!({ "message": "Not Found" }));
}

#[laravel::test]
async fn spa_routes_answer_with_json_even_when_html_is_preferred(app: Application) {
    app.get("/api/v1/meta")
        .header("accept", "text/html")
        .await
        .assert_ok()
        .assert_header("content-type", "application/json");
}
