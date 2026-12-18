use app::models::{Allocation, Egg, Node, Server, User};
use laravel::db::Json;
use laravel::model::create;
use laravel::testing::prelude::*;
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
