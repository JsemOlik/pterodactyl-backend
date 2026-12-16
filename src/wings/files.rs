//! A server's files, through Wings' `/api/servers/{uuid}/files` endpoints.

use laravel::http::client;
use laravel::prelude::*;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::wings;
use crate::models::{Node, Server};

/// A file or directory, as Wings describes it.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FileObject {
    pub name: String,
    /// When the file was created (RFC 3339).
    pub created: String,
    /// When the file was last changed (RFC 3339).
    pub modified: String,
    /// The mode as `ls -l` shows it, like `-rw-r--r--`.
    pub mode: String,
    /// The permission bits in octal, like `644`.
    pub mode_bits: String,
    /// The size in bytes.
    pub size: i64,
    pub directory: bool,
    pub file: bool,
    pub symlink: bool,
    pub mime: String,
}

/// A file being renamed or moved, relative to the request's `root`.
#[derive(Debug, Clone, Serialize)]
pub struct Rename<'a> {
    pub from: &'a str,
    pub to: &'a str,
}

/// A file's new permission bits, in octal.
#[derive(Debug, Clone, Serialize)]
pub struct Chmod<'a> {
    pub file: &'a str,
    pub mode: &'a str,
}

/// What to fetch for `pull`.
#[derive(Debug, Clone, Serialize)]
pub struct Pull<'a> {
    pub url: &'a str,
    #[serde(rename = "root")]
    pub directory: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_name: Option<&'a str>,
    pub use_header: bool,
    pub foreground: bool,
}

fn path(server: &Server, endpoint: &str) -> String {
    format!("/api/servers/{}/files/{endpoint}", server.uuid)
}

pub async fn list(node: &Node, server: &Server, directory: &str) -> Result<Vec<FileObject>, client::Error> {
    wings(node)
        .get(path(server, "list-directory"))
        .query([("directory", directory)])
        .await?
        .json()
}

/// A file's contents, or `None` when it's larger than `limit` bytes. A file that's too large isn't downloaded.
pub async fn contents(node: &Node, server: &Server, file: &str, limit: u64) -> Result<Option<Vec<u8>>, client::Error> {
    let response = wings(node)
        .get(path(server, "contents"))
        .query([("file", file)])
        .stream()
        .await?;
    let too_large = response
        .header("content-length")
        .and_then(|length| length.parse::<u64>().ok())
        .is_some_and(|length| length > limit);
    if too_large {
        return Ok(None);
    }
    let response = response.into_response().await?;

    Ok((response.bytes().len() as u64 <= limit).then(|| response.bytes().to_vec()))
}

pub async fn write(node: &Node, server: &Server, file: &str, contents: Vec<u8>) -> Result<(), client::Error> {
    wings(node)
        .post(path(server, "write"))
        .query([("file", file)])
        .body(contents, "application/octet-stream")
        .await?;

    Ok(())
}

pub async fn create_directory(node: &Node, server: &Server, root: &str, name: &str) -> Result<(), client::Error> {
    wings(node)
        .post(path(server, "create-directory"))
        .json(serde_json::json!({ "name": name, "path": root }))
        .await?;

    Ok(())
}

pub async fn rename(node: &Node, server: &Server, root: &str, files: &[Rename<'_>]) -> Result<(), client::Error> {
    wings(node)
        .put(path(server, "rename"))
        .json(serde_json::json!({ "root": root, "files": files }))
        .await?;

    Ok(())
}

/// Copies a file next to itself, as `name copy.ext`.
pub async fn copy(node: &Node, server: &Server, location: &str) -> Result<(), client::Error> {
    wings(node)
        .post(path(server, "copy"))
        .json(serde_json::json!({ "location": location }))
        .await?;

    Ok(())
}

pub async fn delete(node: &Node, server: &Server, root: &str, files: &[String]) -> Result<(), client::Error> {
    wings(node)
        .post(path(server, "delete"))
        .json(serde_json::json!({ "root": root, "files": files }))
        .await?;

    Ok(())
}

/// Archives `files` into a new `.tar.gz` in `root`, and returns it.
pub async fn compress(node: &Node, server: &Server, root: &str, files: &[String]) -> Result<FileObject, client::Error> {
    // A big archive takes a while; Wings answers once it's written.
    wings(node)
        .timeout(15.minutes())
        .post(path(server, "compress"))
        .json(serde_json::json!({ "root": root, "files": files }))
        .await?
        .json()
}

pub async fn decompress(node: &Node, server: &Server, root: &str, file: &str) -> Result<(), client::Error> {
    wings(node)
        .timeout(15.minutes())
        .post(path(server, "decompress"))
        .json(serde_json::json!({ "root": root, "file": file }))
        .await?;

    Ok(())
}

pub async fn chmod(node: &Node, server: &Server, root: &str, files: &[Chmod<'_>]) -> Result<(), client::Error> {
    wings(node)
        .post(path(server, "chmod"))
        .json(serde_json::json!({ "root": root, "files": files }))
        .await?;

    Ok(())
}

/// Has Wings download `url` into the server. Unless `foreground` is set, Wings answers before the download ends.
pub async fn pull(node: &Node, server: &Server, pull: &Pull<'_>) -> Result<(), client::Error> {
    let request = wings(node);
    let request = if pull.foreground {
        request.timeout(15.minutes())
    } else {
        request
    };
    request.post(path(server, "pull")).json(pull).await?;

    Ok(())
}

/// The response for a failed file request. Wings' own refusals (a missing file, a path outside the server, a full
/// disk) keep their status and message; Wings failing gives a 502 with what it said, and no answer a 502 saying so.
pub fn error(node: &Node, server: &Server, error: client::Error) -> laravel::Error {
    #[derive(Deserialize)]
    struct WingsError {
        error: String,
    }

    tracing::warn!(server = server.id, %error, "a file request to Wings failed");
    let client::Error::Status(response) = &error else {
        return laravel::abort_with(502, format!("Couldn't reach Wings on {}.", node.name));
    };
    let message = response.json::<WingsError>().map(|body| body.error).ok();
    match response.status().as_u16() {
        status @ (400 | 404 | 409 | 413 | 422) => laravel::abort_with(
            if status == 400 { 422 } else { status },
            message.unwrap_or_else(|| "Wings refused the request.".to_owned()),
        ),
        _ => laravel::abort_with(
            502,
            match message {
                Some(message) => format!("Wings on {} couldn't do that: {message}", node.name),
                None => format!("Wings on {} couldn't do that.", node.name),
            },
        ),
    }
}
