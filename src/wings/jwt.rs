//! Tokens the browser hands to Wings directly. They're HS256, signed with the node's daemon token.

use jsonwebtoken::{EncodingKey, Header, encode};
use laravel::str::Uuid;
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::models::{Node, User};

#[derive(Serialize)]
pub struct WebsocketClaims {
    iss: String,
    aud: Vec<String>,
    jti: String,
    iat: i64,
    nbf: i64,
    exp: i64,
    unique_id: String,
    scope: &'static str,
    user_uuid: String,
    server_uuid: String,
    permissions: Vec<String>,
}

/// A websocket token for `user` on the server, valid for ten minutes.
pub fn websocket(node: &Node, user: &User, server_uuid: Uuid, permissions: Vec<String>) -> laravel::Result<String> {
    let now = laravel::now().timestamp().as_second();
    // Wings rejects tokens issued at or before the moment it denied a user's tokens, or before it booted, and
    // compares those nanosecond instants with our whole-second `iat`. Issuing a second ahead keeps a token made
    // right after either event usable. Wings doesn't check `iat` against the clock.
    let issued_at = now + 1;

    let claims = WebsocketClaims {
        iss: laravel::config().app.url.clone(),
        aud: vec![node.connection_address()],
        jti: jti(user, server_uuid),
        iat: issued_at,
        nbf: now - 300,
        exp: now + 600,
        unique_id: laravel::str::random(16),
        scope: "websocket",
        user_uuid: user.uuid.to_string(),
        server_uuid: server_uuid.to_string(),
        permissions,
    };

    sign(node, &claims)
}

#[derive(Serialize)]
pub struct FileClaims {
    iss: String,
    aud: Vec<String>,
    jti: String,
    iat: i64,
    nbf: i64,
    exp: i64,
    /// Wings accepts each file token once.
    unique_id: String,
    scope: &'static str,
    user_uuid: String,
    server_uuid: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    file_path: Option<String>,
}

/// A one-time token for downloading `file_path` from the server, valid for fifteen minutes.
pub fn file_download(node: &Node, user: &User, server_uuid: Uuid, file_path: &str) -> laravel::Result<String> {
    file(node, user, server_uuid, "file-download", Some(file_path.to_owned()))
}

/// A one-time token for uploading files to the server, valid for fifteen minutes.
pub fn file_upload(node: &Node, user: &User, server_uuid: Uuid) -> laravel::Result<String> {
    file(node, user, server_uuid, "file-upload", None)
}

fn file(
    node: &Node,
    user: &User,
    server_uuid: Uuid,
    scope: &'static str,
    file_path: Option<String>,
) -> laravel::Result<String> {
    let now = laravel::now().timestamp().as_second();
    let claims = FileClaims {
        iss: laravel::config().app.url.clone(),
        aud: vec![node.connection_address()],
        jti: jti(user, server_uuid),
        // Ahead of now for the same reason as the websocket token.
        iat: now + 1,
        nbf: now - 300,
        exp: now + 900,
        unique_id: laravel::str::random(16),
        scope,
        user_uuid: user.uuid.to_string(),
        server_uuid: server_uuid.to_string(),
        file_path,
    };

    sign(node, &claims)
}

#[derive(Serialize)]
pub struct BackupClaims {
    iss: String,
    aud: Vec<String>,
    jti: String,
    iat: i64,
    nbf: i64,
    exp: i64,
    /// Wings accepts each backup token once.
    unique_id: String,
    scope: &'static str,
    user_uuid: String,
    server_uuid: String,
    backup_uuid: String,
}

/// A one-time token for downloading a backup stored on the node, valid for fifteen minutes.
pub fn backup_download(node: &Node, user: &User, server_uuid: Uuid, backup_uuid: Uuid) -> laravel::Result<String> {
    let now = laravel::now().timestamp().as_second();
    let claims = BackupClaims {
        iss: laravel::config().app.url.clone(),
        aud: vec![node.connection_address()],
        jti: jti(user, server_uuid),
        // Ahead of now for the same reason as the websocket token.
        iat: now + 1,
        nbf: now - 300,
        exp: now + 900,
        unique_id: laravel::str::random(16),
        scope: "backup-download",
        user_uuid: user.uuid.to_string(),
        server_uuid: server_uuid.to_string(),
        backup_uuid: backup_uuid.to_string(),
    };

    sign(node, &claims)
}

#[derive(Serialize)]
pub struct TransferClaims {
    iss: String,
    aud: Vec<String>,
    jti: String,
    iat: i64,
    nbf: i64,
    exp: i64,
    /// The server being sent.
    sub: String,
    scope: &'static str,
}

/// The token the old node's Wings shows the new node's when it sends the server, signed with the new node's key.
/// It lasts fifteen minutes, which is how long the old node has to start sending.
pub fn transfer(target: &Node, server_uuid: Uuid) -> laravel::Result<String> {
    let now = laravel::now().timestamp().as_second();
    let claims = TransferClaims {
        iss: laravel::config().app.url.clone(),
        aud: vec![target.connection_address()],
        jti: server_uuid.to_string(),
        // Ahead of now for the same reason as the websocket token.
        iat: now + 1,
        nbf: now - 300,
        exp: now + 900,
        sub: server_uuid.to_string(),
        scope: "transfer",
    };

    sign(target, &claims)
}

/// The id Wings denies a user's websocket tokens for a server by. It stays the same for every token the user gets
/// for that server, so one deny covers all of them.
pub fn jti(user: &User, server_uuid: Uuid) -> String {
    hex::encode(Sha256::digest(format!("{}:{server_uuid}", user.uuid)))
}

fn sign(node: &Node, claims: &impl Serialize) -> laravel::Result<String> {
    let failed =
        |error: jsonwebtoken::errors::Error| laravel::Error::msg(format!("couldn't sign a Wings token: {error}"));
    let key = EncodingKey::from_secret(node.daemon_token.as_str().as_bytes()).map_err(failed)?;
    encode(&Header::default(), claims, &key).map_err(failed)
}
