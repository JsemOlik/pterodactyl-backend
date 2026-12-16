use std::net::IpAddr;

use app::models::{Allocation, ExpandError, Node, Server, User};
use laravel::model::{create, update};
use laravel::testing::prelude::*;

fn ports(specs: &[&str]) -> Result<Vec<u16>, ExpandError> {
    Allocation::ports(&specs.iter().map(ToString::to_string).collect::<Vec<_>>())
}

#[test]
fn ports_and_ranges_expand_without_duplicates() {
    assert_eq!(
        ports(&["25565", " 25565-25567 ", "25570"]),
        Ok(vec![25565, 25566, 25567, 25570])
    );
    assert!(ports(&["1024"]).is_err(), "system ports are refused");
    assert!(ports(&["65536"]).is_err());
    assert!(ports(&["25570-25565"]).is_err());
    assert!(ports(&["2000-3000"]).is_err(), "a range spans at most 1000 ports");
    assert_eq!(ports(&["2000-2999"]).unwrap().len(), 1000);
    assert!(ports(&["abc", "25565-"]).is_err());
}

#[test]
fn addresses_expand_small_cidr_blocks() {
    assert_eq!(
        Allocation::addresses("10.0.0.5").unwrap(),
        vec!["10.0.0.5".parse::<IpAddr>().unwrap()]
    );
    assert_eq!(Allocation::addresses("10.0.0.0/30").unwrap().len(), 2);
    assert_eq!(Allocation::addresses("10.0.0.0/25").unwrap().len(), 126);
    assert!(Allocation::addresses("10.0.0.0/24").is_err());
    assert_eq!(Allocation::addresses("2001:db8::/126").unwrap().len(), 4);
    assert!(Allocation::addresses("node1.example.com").is_err());
}

#[laravel::test]
async fn admins_can_add_allocations(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let node = Node::factory().create().await?;

    app.post(format!("/api/v1/admin/nodes/{}/allocations", node.id))
        .acting_as(&admin)
        .json(json!({ "ip": "10.0.0.0/30", "ports": ["25565", "25570-25572"], "ip_alias": "play.example.com" }))
        .await
        .assert_created()
        .assert_json_path("created", json!(8));

    // Adding them again skips the ones the node has.
    app.post(format!("/api/v1/admin/nodes/{}/allocations", node.id))
        .acting_as(&admin)
        .json(json!({ "ip": "10.0.0.1", "ports": ["25565", "25566"] }))
        .await
        .assert_json_path("created", json!(1));

    app.get(format!("/api/v1/admin/nodes/{}/allocations?ip=10.0.0.1", node.id))
        .acting_as(&admin)
        .await
        .assert_ok()
        .assert_json_path("total", json!(5))
        .assert_json_path("data.0.port", json!(25565))
        .assert_json_path("data.0.ip_alias", json!("play.example.com"))
        .assert_json_path("data.1.port", json!(25566))
        .assert_json_path("data.1.ip_alias", json!(null));

    app.get(format!("/api/v1/admin/nodes/{}/allocations/ips", node.id))
        .acting_as(&admin)
        .await
        .assert_ok()
        .assert_json(json!(["10.0.0.1", "10.0.0.2"]));

    Ok(())
}

#[laravel::test]
async fn bad_addresses_and_ports_are_refused(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let node = Node::factory().create().await?;
    let url = format!("/api/v1/admin/nodes/{}/allocations", node.id);

    app.post(&url)
        .acting_as(&admin)
        .json(json!({ "ip": "10.0.0.0/16", "ports": ["25565"] }))
        .await
        .assert_invalid_messages(&[("ip", "at most /25")]);

    app.post(&url)
        .acting_as(&admin)
        .json(json!({ "ip": "10.0.0.1", "ports": ["80"] }))
        .await
        .assert_invalid(&["ports"]);

    app.post(&url)
        .acting_as(&admin)
        .json(json!({ "ip": "10.0.0.0/25", "ports": ["20000-20099"] }))
        .await
        .assert_invalid_messages(&[("ports", "at most 5000")]);

    assert_eq!(Allocation::query().count().await?, 0);

    Ok(())
}

#[laravel::test]
async fn allocations_can_be_filtered_by_use(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let node = Node::factory().create().await?;
    let mut used = Allocation::factory().for_(Allocation::node, &node).create().await?;
    let server = create!(Server::factory() { node: &node, allocation: &used }).await?;
    update!(used {
        server_id: Some(server.id),
        notes: Some("lobby".to_owned())
    })
    .await?;
    Allocation::factory()
        .count(2)
        .for_(Allocation::node, &node)
        .create()
        .await?;
    Allocation::factory().create().await?;

    let url = format!("/api/v1/admin/nodes/{}/allocations", node.id);
    app.get(&url)
        .acting_as(&admin)
        .await
        .assert_json_path("total", json!(3));
    app.get(format!("{url}?assigned=true"))
        .acting_as(&admin)
        .await
        .assert_json_path("total", json!(1))
        .assert_json_path("data.0.server_id", json!(server.id));
    app.get(format!("{url}?assigned=false"))
        .acting_as(&admin)
        .await
        .assert_json_path("total", json!(2));
    app.get(format!("{url}?search=lob"))
        .acting_as(&admin)
        .await
        .assert_json_path("total", json!(1));

    Ok(())
}

#[laravel::test]
async fn aliases_and_notes_can_be_changed(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let allocation = Allocation::factory().create().await?;
    let other_node = Node::factory().create().await?;

    app.put(format!(
        "/api/v1/admin/nodes/{}/allocations/{}",
        allocation.node_id, allocation.id
    ))
    .acting_as(&admin)
    .json(json!({ "ip_alias": "mc.example.com", "notes": "  " }))
    .await
    .assert_ok()
    .assert_json_path("ip_alias", json!("mc.example.com"))
    .assert_json_path("notes", json!(null));

    app.put(format!(
        "/api/v1/admin/nodes/{}/allocations/{}",
        other_node.id, allocation.id
    ))
    .acting_as(&admin)
    .json(json!({ "ip_alias": null, "notes": null }))
    .await
    .assert_not_found();

    Ok(())
}

#[laravel::test]
async fn allocations_in_use_are_kept(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let node = Node::factory().create().await?;
    let mut used = Allocation::factory().for_(Allocation::node, &node).create().await?;
    let server = create!(Server::factory() { node: &node, allocation: &used }).await?;
    update!(used {
        server_id: Some(server.id)
    })
    .await?;
    let free = Allocation::factory().for_(Allocation::node, &node).create().await?;
    let url = format!("/api/v1/admin/nodes/{}/allocations", node.id);

    app.delete(format!("{url}/{}", used.id))
        .acting_as(&admin)
        .await
        .assert_status(409);

    app.delete(&url)
        .acting_as(&admin)
        .json(json!({ "ids": [used.id, free.id] }))
        .await
        .assert_status(409);
    assert_eq!(
        Allocation::query().count().await?,
        2,
        "nothing is deleted when one is in use"
    );

    // By IP, the free ones go and the used one stays.
    app.delete(&url)
        .acting_as(&admin)
        .json(json!({ "ip": "192.0.2.10" }))
        .await
        .assert_ok()
        .assert_json_path("deleted", json!(1));
    assert!(Allocation::find(used.id).await?.is_some());

    app.delete(&url)
        .acting_as(&admin)
        .json(json!({}))
        .await
        .assert_invalid(&["ids"]);

    Ok(())
}

#[laravel::test]
async fn free_allocations_can_be_deleted_by_id(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let node = Node::factory().create().await?;
    let allocations = Allocation::factory()
        .count(3)
        .for_(Allocation::node, &node)
        .create()
        .await?;
    let elsewhere = Allocation::factory().create().await?;
    let url = format!("/api/v1/admin/nodes/{}/allocations", node.id);

    app.delete(format!("{url}/{}", allocations[0].id))
        .acting_as(&admin)
        .await
        .assert_no_content();

    // An ID from another node is ignored.
    app.delete(&url)
        .acting_as(&admin)
        .json(json!({ "ids": [allocations[1].id, allocations[2].id, elsewhere.id] }))
        .await
        .assert_json_path("deleted", json!(2));
    assert_eq!(Allocation::query().count().await?, 1);

    // Deleting the node takes its allocations with it.
    app.delete(format!("/api/v1/admin/nodes/{}", elsewhere.node_id))
        .acting_as(&admin)
        .await
        .assert_no_content();
    assert_eq!(Allocation::query().count().await?, 0);

    Ok(())
}
