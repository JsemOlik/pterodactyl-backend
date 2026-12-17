use app::models::{Allocation, Node, Server, ServerTransfer, User};
use jsonwebtoken::{DecodingKey, Validation, decode};
use laravel::http::Method;
use laravel::http::client;
use laravel::model::create;
use laravel::testing::prelude::*;

struct Setup {
    admin: User,
    old_node: Node,
    new_node: Node,
    server: Server,
    /// The server's primary allocation on the old node, then its additional one.
    old: [Allocation; 2],
    /// Free allocations on the new node.
    new: [Allocation; 2],
}

async fn setup() -> laravel::Result<Setup> {
    let admin = User::factory().admin().create().await?;
    let old_node = create!(Node::factory() { name: "Old" }).await?;
    let new_node = create!(Node::factory() { name: "New" }).await?;
    let primary = create!(Allocation::factory() { node: &old_node, port: 25565 }).await?;
    let extra = create!(Allocation::factory() { node: &old_node, port: 25566 }).await?;
    let server = create!(Server::factory() { node: &old_node, allocation: &primary, owner: &admin }).await?;
    Allocation::query()
        .filter(Allocation::id.is_in(vec![primary.id, extra.id]))
        .update()
        .server_id(Some(server.id))
        .await?;
    let new = [
        create!(Allocation::factory() { node: &new_node, port: 25565 }).await?,
        create!(Allocation::factory() { node: &new_node, port: 25566 }).await?,
    ];

    Ok(Setup {
        admin,
        old_node,
        new_node,
        server,
        old: [primary, extra],
        new,
    })
}

fn wings_token(node: &Node) -> String {
    format!("{}.{}", node.daemon_token_id, node.daemon_token.as_str())
}

fn transfer_url(setup: &Setup) -> String {
    format!("/api/v1/admin/servers/{}/transfer", setup.server.id)
}

fn input(setup: &Setup) -> serde_json::Value {
    json!({
        "node_id": setup.new_node.id,
        "allocation_id": setup.new[0].id,
        "additional_allocation_ids": [setup.new[1].id],
    })
}

async fn holder(allocation: &Allocation) -> laravel::Result<Option<u64>> {
    Ok(Allocation::find_or_fail(allocation.id).await?.server_id)
}

/// Starts a transfer with Wings accepting it.
async fn start(app: &Application, setup: &Setup) -> laravel::Result<ServerTransfer> {
    let _wings = client::fake().with("*/transfer", 202);
    app.post(transfer_url(setup))
        .acting_as(&setup.admin)
        .json(input(setup))
        .await
        .assert_status(202);

    Ok(ServerTransfer::active(setup.server.id).await?.unwrap())
}

#[derive(serde::Deserialize)]
struct Claims {
    sub: String,
    scope: String,
}

#[laravel::test]
async fn admins_start_moving_a_server(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let wings = client::fake().with("*/transfer", 202);

    let server = app
        .post(transfer_url(&setup))
        .acting_as(&setup.admin)
        .json(input(&setup))
        .await
        .assert_status(202)
        .json();
    assert_eq!(server["transfer"]["old_node"]["name"], "Old");
    assert_eq!(server["transfer"]["new_node"]["name"], "New");
    // It stays put until the files arrive, holding the new allocations meanwhile.
    assert_eq!(server["node"]["id"], setup.old_node.id);
    assert_eq!(holder(&setup.new[0]).await?, Some(setup.server.id));
    assert_eq!(holder(&setup.new[1]).await?, Some(setup.server.id));

    // The old node is told to send it to the new one, with a token the new node's Wings accepts.
    let path = format!(
        "{}/api/servers/{}/transfer",
        setup.old_node.connection_address(),
        setup.server.uuid
    );
    let target = format!("{}/api/transfers", setup.new_node.connection_address());
    wings.assert_sent(|request| {
        let body = request.json::<serde_json::Value>().unwrap_or_default();
        let token = body["token"].as_str().unwrap_or_default().trim_start_matches("Bearer ");
        let key = DecodingKey::from_secret(setup.new_node.daemon_token.as_str().as_bytes()).unwrap();
        let validation = Validation {
            validate_aud: false,
            ..Validation::default()
        };
        let claims = decode::<Claims>(token, &key, &validation).map(|data| data.claims);
        request.method() == Method::POST
            && request.url() == path
            && body["url"] == target.as_str()
            && body["server"]["start_on_completion"] == false
            && claims.is_ok_and(|claims| claims.sub == setup.server.uuid.to_string() && claims.scope == "transfer")
    });

    // One move at a time.
    app.post(transfer_url(&setup))
        .acting_as(&setup.admin)
        .json(input(&setup))
        .await
        .assert_status(409);

    Ok(())
}

#[laravel::test]
async fn the_new_node_gets_the_server_and_reports_it_arrived(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    start(&app, &setup).await?;
    let uuid = setup.server.uuid;
    let stranger = Node::factory().create().await?;

    // The new node fetches the configuration while the server is still the old node's.
    app.get(format!("/api/remote/servers/{uuid}"))
        .token(wings_token(&setup.new_node))
        .await
        .assert_ok();
    app.get(format!("/api/remote/servers/{uuid}"))
        .token(wings_token(&stranger))
        .await
        .assert_forbidden();

    // Only the new node may say it arrived.
    app.post(format!("/api/remote/servers/{uuid}/transfer/success"))
        .token(wings_token(&setup.old_node))
        .await
        .assert_forbidden();

    let wings = client::fake().with("*/sync", 204).with("*", 204);
    app.post(format!("/api/remote/servers/{uuid}/transfer/success"))
        .token(wings_token(&setup.new_node))
        .await
        .assert_no_content();

    let server = Server::find_or_fail(setup.server.id).await?;
    assert_eq!(server.node_id, setup.new_node.id);
    assert_eq!(server.allocation_id, setup.new[0].id);
    assert_eq!(holder(&setup.old[0]).await?, None);
    assert_eq!(holder(&setup.old[1]).await?, None);
    assert_eq!(holder(&setup.new[1]).await?, Some(server.id));
    assert!(ServerTransfer::active(server.id).await?.is_none());

    // The new node reloads the configuration, and the old one deletes its copy.
    let sync = format!("{}/api/servers/{uuid}/sync", setup.new_node.connection_address());
    let delete = format!("{}/api/servers/{uuid}", setup.old_node.connection_address());
    wings.assert_sent(|request| request.method() == Method::POST && request.url() == sync);
    wings.assert_sent(|request| request.method() == Method::DELETE && request.url() == delete);

    // It's over, so nothing more can be reported.
    app.post(format!("/api/remote/servers/{uuid}/transfer/failure"))
        .token(wings_token(&setup.new_node))
        .await
        .assert_status(409);

    Ok(())
}

#[laravel::test]
async fn a_failed_transfer_leaves_the_server_where_it_was(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    start(&app, &setup).await?;

    app.post(format!("/api/remote/servers/{}/transfer/failure", setup.server.uuid))
        .token(wings_token(&setup.old_node))
        .await
        .assert_no_content();

    let server = Server::find_or_fail(setup.server.id).await?;
    assert_eq!(server.node_id, setup.old_node.id);
    assert_eq!(server.allocation_id, setup.old[0].id);
    assert_eq!(holder(&setup.old[1]).await?, Some(server.id));
    assert_eq!(holder(&setup.new[0]).await?, None);
    assert_eq!(holder(&setup.new[1]).await?, None);
    assert!(ServerTransfer::active(server.id).await?.is_none());

    Ok(())
}

#[laravel::test]
async fn admins_can_give_up_on_a_transfer(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    start(&app, &setup).await?;

    // Even when the old node can't be reached, as when it went away mid-transfer.
    let _wings = client::fake().with("*", client::failed_connection());
    let server = app
        .delete(transfer_url(&setup))
        .acting_as(&setup.admin)
        .await
        .assert_ok()
        .json();
    assert_eq!(server["transfer"], serde_json::Value::Null);
    assert_eq!(holder(&setup.new[0]).await?, None);

    app.delete(transfer_url(&setup))
        .acting_as(&setup.admin)
        .await
        .assert_status(409);

    Ok(())
}

#[laravel::test]
async fn when_wings_wont_send_it_nothing_changes(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let _wings = client::fake().with("*", client::failed_connection());

    app.post(transfer_url(&setup))
        .acting_as(&setup.admin)
        .json(input(&setup))
        .await
        .assert_status(502);

    assert!(ServerTransfer::active(setup.server.id).await?.is_none());
    assert_eq!(holder(&setup.new[0]).await?, None);
    assert_eq!(holder(&setup.new[1]).await?, None);

    Ok(())
}

#[laravel::test]
async fn targets_are_checked(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let _wings = client::fake().with("*/transfer", 202);
    let post = |body: serde_json::Value| app.post(transfer_url(&setup)).acting_as(&setup.admin).json(body);

    // Its own node.
    post(json!({ "node_id": setup.old_node.id, "allocation_id": setup.old[0].id }))
        .await
        .assert_invalid(&["node_id"]);
    // An allocation on another node.
    post(json!({ "node_id": setup.new_node.id, "allocation_id": setup.old[0].id }))
        .await
        .assert_invalid(&["allocation_id"]);
    // A taken one.
    let other = create!(Server::factory() { node: &setup.new_node, allocation: &setup.new[1] }).await?;
    Allocation::query()
        .filter(Allocation::id.eq(setup.new[1].id))
        .update()
        .server_id(Some(other.id))
        .await?;
    post(input(&setup))
        .await
        .assert_invalid(&["additional_allocation_ids.0"]);

    // A node without room for it.
    let small = create!(Node::factory() { memory: 1, memory_overallocate: 0 }).await?;
    let spot = create!(Allocation::factory() { node: &small }).await?;
    post(json!({ "node_id": small.id, "allocation_id": spot.id }))
        .await
        .assert_invalid(&["node_id"]);

    // A node in maintenance.
    let resting = create!(Node::factory() { maintenance_mode: true }).await?;
    let spot = create!(Allocation::factory() { node: &resting }).await?;
    post(json!({ "node_id": resting.id, "allocation_id": spot.id }))
        .await
        .assert_invalid(&["node_id"]);

    assert!(ServerTransfer::active(setup.server.id).await?.is_none());

    Ok(())
}

#[laravel::test]
async fn a_moving_server_is_off_limits(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    start(&app, &setup).await?;
    let owner = User::factory().create().await?;
    Server::query()
        .filter(Server::id.eq(setup.server.id))
        .update()
        .owner_id(owner.id)
        .await?;
    let uuid = setup.server.uuid;

    let server = app
        .get(format!("/api/v1/servers/{uuid}"))
        .acting_as(&owner)
        .await
        .assert_ok()
        .json();
    assert_eq!(server["is_transferring"], true);
    let listed = app.get("/api/v1/servers").acting_as(&owner).await.assert_ok().json();
    assert_eq!(listed["data"][0]["is_transferring"], true);

    app.post(format!("/api/v1/servers/{uuid}/power"))
        .acting_as(&owner)
        .json(json!({ "signal": "start" }))
        .await
        .assert_status(409);
    app.get(format!("/api/v1/servers/{uuid}/websocket"))
        .acting_as(&owner)
        .await
        .assert_status(409);
    // Root admins can watch it move.
    app.get(format!("/api/v1/servers/{uuid}/websocket"))
        .acting_as(&setup.admin)
        .await
        .assert_ok();

    // And it can't be deleted halfway.
    app.delete(format!("/api/v1/admin/servers/{}", setup.server.id))
        .acting_as(&setup.admin)
        .await
        .assert_status(409);

    Ok(())
}

#[laravel::test]
async fn a_late_report_leaves_a_finished_transfer_alone(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let transfer = start(&app, &setup).await?;
    let _wings = client::fake().with("*", 204);
    app.post(format!("/api/remote/servers/{}/transfer/success", setup.server.uuid))
        .token(wings_token(&setup.new_node))
        .await
        .assert_no_content();

    // As when a cancel and Wings' own report of it cross.
    app::transfers::fail(&transfer).await?;
    assert!(app::transfers::complete(&transfer).await.is_err());

    let server = Server::find_or_fail(setup.server.id).await?;
    assert_eq!(server.node_id, setup.new_node.id);
    assert_eq!(holder(&setup.new[0]).await?, Some(server.id));
    assert_eq!(holder(&setup.new[1]).await?, Some(server.id));
    assert_eq!(ServerTransfer::find_or_fail(transfer.id).await?.successful, Some(true));

    Ok(())
}
