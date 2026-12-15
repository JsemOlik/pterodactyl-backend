use app::models::{Location, Node, User};
use laravel::testing::prelude::*;

#[laravel::test]
async fn only_root_admins_reach_the_admin_api(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;

    app.get("/api/v1/admin/locations").await.assert_unauthorized();
    app.get("/api/v1/admin/locations")
        .acting_as(&user)
        .await
        .assert_forbidden();

    // An API key acts as its owner, so an admin's key reaches the admin API.
    let admin = User::factory().admin().create().await?;
    let key = app
        .post("/api/v1/account/api-keys")
        .acting_as(&admin)
        .json(json!({ "description": "CI" }))
        .await;
    let token = key.json()["token"].as_str().unwrap().to_owned();
    app.get("/api/v1/admin/locations")
        .header("authorization", format!("Bearer {token}"))
        .await
        .assert_ok();

    Ok(())
}

#[laravel::test]
async fn admins_can_manage_locations(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;

    let created = app
        .post("/api/v1/admin/locations")
        .acting_as(&admin)
        .json(json!({ "short": "fra1", "long": "Frankfurt, Germany" }))
        .await;
    created
        .assert_created()
        .assert_json_path("short", json!("fra1"))
        .assert_json_path("nodes_count", json!(0));
    let id = created.json()["id"].as_u64().unwrap();
    let location = Location::find(id).await?.unwrap();
    Node::factory()
        .count(2)
        .for_(Node::location, &location)
        .create()
        .await?;

    app.get("/api/v1/admin/locations?search=frank")
        .acting_as(&admin)
        .await
        .assert_ok()
        .assert_json_path("total", json!(1))
        .assert_json_path("data.0.nodes_count", json!(2));

    app.put(format!("/api/v1/admin/locations/{id}"))
        .acting_as(&admin)
        .json(json!({ "short": "fra1", "long": null }))
        .await
        .assert_ok()
        .assert_json_path("long", json!(null));

    Ok(())
}

#[laravel::test]
async fn short_codes_are_unique(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let taken = Location::factory().create().await?;
    let other = Location::factory().create().await?;

    app.post("/api/v1/admin/locations")
        .acting_as(&admin)
        .json(json!({ "short": &taken.short }))
        .await
        .assert_invalid(&["short"]);

    app.put(format!("/api/v1/admin/locations/{}", other.id))
        .acting_as(&admin)
        .json(json!({ "short": &taken.short }))
        .await
        .assert_invalid(&["short"]);

    Ok(())
}

#[laravel::test]
async fn locations_with_nodes_cant_be_deleted(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let node = Node::factory().create().await?;
    let empty = Location::factory().create().await?;

    app.delete(format!("/api/v1/admin/locations/{}", node.location_id))
        .acting_as(&admin)
        .await
        .assert_status(409);

    app.delete(format!("/api/v1/admin/locations/{}", empty.id))
        .acting_as(&admin)
        .await
        .assert_no_content();
    assert_eq!(Location::query().count().await?, 1);

    Ok(())
}
