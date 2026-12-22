//! Asks a Minecraft: Java Edition server how many players it has, with the server list ping the game's own
//! multiplayer screen uses. It goes straight to the server's port, so it needs no plugin, query setting or
//! outside service, and it doesn't touch the console.

use std::io;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use utoipa::ToSchema;

use crate::models::{Allocation, Node};

/// How long the whole ping may take.
const TIMEOUT: Duration = Duration::from_secs(3);
/// Large enough for a status with a 64×64 favicon, small enough that a misbehaving server can't make us buffer much.
const MAX_RESPONSE: usize = 256 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct PlayerCount {
    pub online: u32,
    pub max: u32,
}

/// What a server says about itself and who's on it.
#[derive(Debug, PartialEq, Eq)]
pub struct Status {
    pub count: PlayerCount,
    /// Some of the players online: the game picks 12, and servers can leave them out.
    pub names: Vec<String>,
}

/// Where to ping a server: its primary allocation, or the node's address when that's bound to every IP.
pub fn address(node: &Node, allocation: &Allocation) -> Option<(String, u16)> {
    let host = if allocation.ip.is_unspecified() {
        node.fqdn.clone()
    } else {
        allocation.ip.to_string()
    };

    Some((host, u16::try_from(allocation.port).ok()?))
}

/// Pings the server at `host:port` and reads its player count.
pub async fn player_count(host: &str, port: u16) -> io::Result<PlayerCount> {
    Ok(status(host, port).await?.count)
}

/// Pings the server at `host:port`.
pub async fn status(host: &str, port: u16) -> io::Result<Status> {
    tokio::time::timeout(TIMEOUT, ping(host, port))
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "the server didn't answer in time"))?
}

async fn ping(host: &str, port: u16) -> io::Result<Status> {
    let mut stream = TcpStream::connect((host, port)).await?;

    // Handshake: protocol -1 ("whichever you speak"), the address we dialled, next state 1 (status).
    let mut handshake = Vec::new();
    write_varint(&mut handshake, 0x00);
    write_varint(&mut handshake, -1);
    write_string(&mut handshake, host);
    handshake.extend_from_slice(&port.to_be_bytes());
    write_varint(&mut handshake, 1);

    let mut out = Vec::new();
    write_packet(&mut out, &handshake);
    write_packet(&mut out, &[0x00]); // status request
    stream.write_all(&out).await?;

    let length = read_varint(&mut stream).await?;
    let length = usize::try_from(length)
        .ok()
        .filter(|length| *length <= MAX_RESPONSE)
        .ok_or_else(|| invalid("the status response is too large"))?;
    let mut packet = vec![0; length];
    stream.read_exact(&mut packet).await?;

    parse_status(&packet)
}

/// Reads the status response packet: id 0, then the status JSON as a string.
fn parse_status(packet: &[u8]) -> io::Result<Status> {
    let mut cursor = packet;
    if read_varint_slice(&mut cursor)? != 0x00 {
        return Err(invalid("not a status response"));
    }
    let length = usize::try_from(read_varint_slice(&mut cursor)?).map_err(|_| invalid("bad string length"))?;
    let json = cursor.get(..length).ok_or_else(|| invalid("the status is cut short"))?;

    #[derive(Deserialize)]
    struct Answer {
        players: Players,
    }
    #[derive(Deserialize)]
    struct Players {
        #[serde(flatten)]
        count: PlayerCount,
        sample: Option<Vec<Player>>,
    }
    #[derive(Deserialize)]
    struct Player {
        name: String,
    }
    let players = serde_json::from_slice::<Answer>(json)
        .map_err(|_| invalid("the status has no player count"))?
        .players;
    let mut names: Vec<String> = players
        .sample
        .unwrap_or_default()
        .into_iter()
        .map(|player| player.name)
        // Players who hide show up as "Anonymous Player", and plugins put whole messages here.
        .filter(|name| is_player_name(name))
        .collect();
    names.sort_by_key(|name| name.to_lowercase());
    names.dedup();

    Ok(Status {
        count: players.count,
        names,
    })
}

/// Whether it can be a player's name. Geyser puts a character like `.` in front of the names of Bedrock players. This
/// also keeps selectors like `@a`, and more commands, out of what's typed into the console.
pub fn is_player_name(name: &str) -> bool {
    let rest = name.strip_prefix(['.', '*', '+', '-', '!']).unwrap_or(name);

    (1..=20).contains(&rest.len()) && rest.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_owned())
}

fn write_varint(buffer: &mut Vec<u8>, value: i32) {
    let mut value = value as u32;
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        if value == 0 {
            buffer.push(byte);
            return;
        }
        buffer.push(byte | 0x80);
    }
}

fn write_string(buffer: &mut Vec<u8>, value: &str) {
    write_varint(buffer, value.len() as i32);
    buffer.extend_from_slice(value.as_bytes());
}

fn write_packet(buffer: &mut Vec<u8>, body: &[u8]) {
    write_varint(buffer, body.len() as i32);
    buffer.extend_from_slice(body);
}

async fn read_varint(stream: &mut TcpStream) -> io::Result<i32> {
    let mut bytes = Vec::with_capacity(5);
    loop {
        let byte = stream.read_u8().await?;
        bytes.push(byte);
        if byte & 0x80 == 0 || bytes.len() == 5 {
            return read_varint_slice(&mut bytes.as_slice());
        }
    }
}

fn read_varint_slice(cursor: &mut &[u8]) -> io::Result<i32> {
    let mut value: u32 = 0;
    for shift in (0..35).step_by(7) {
        let (&byte, rest) = cursor
            .split_first()
            .ok_or_else(|| invalid("the response is cut short"))?;
        *cursor = rest;
        value |= u32::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Ok(value as i32);
        }
    }
    Err(invalid("a number is too long"))
}

#[cfg(test)]
mod tests {
    use super::is_player_name;

    #[test]
    fn only_names_are_names() {
        for name in ["Notch", "a_b_1", ".BedrockPlayer", "*Steve"] {
            assert!(is_player_name(name), "{name}");
        }
        for name in [
            "",
            ".",
            "@a",
            "Anonymous Player",
            "Steve\nop Alex",
            "Zoë",
            "aaaaaaaaaaaaaaaaaaaaaaaaaa",
        ] {
            assert!(!is_player_name(name), "{name}");
        }
    }
}
