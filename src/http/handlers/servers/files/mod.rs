//! A server's files. Every call goes through Wings; the panel only checks permissions and records activity.

pub mod archives;
pub mod chmod;
pub mod contents;
pub mod copy;
pub mod delete;
pub mod download;
pub mod extract;
pub mod folders;
pub mod pull;
pub mod rename;
pub mod search;
pub mod upload;

use laravel::prelude::*;

use crate::http::server_access::ClientServer;
use crate::permissions::Permission;
use crate::wings::files::{self, FileObject};

#[laravel::query]
pub struct ListFiles {
    /// The directory to list, from the server's root.
    #[default = "/".to_owned()]
    #[validate(max_length(4096))]
    directory: String,
}

/// List a directory.
#[utoipa::path(
    get,
    path = "/api/v1/servers/{server}/files/list", operation_id = "listMyServerFiles",
    tag = "files",
    params(
        ("server" = String, Path, description = "The server's UUID or short id"),
        ("directory" = Option<String>, Query, description = "The directory to list (default `/`)"),
    ),
    responses(
        (status = 200, body = Vec<FileObject>),
        (status = 403),
        (status = 404, description = "No such server, or no such directory"),
        (status = 409),
        (status = 502)
    )
)]
pub async fn index(access: ClientServer, Query(query): Query<ListFiles>) -> laravel::Result<Json<Vec<FileObject>>> {
    access.authorize(Permission::FileRead)?;

    let entries = files::list(&access.node, &access.server, &query.directory)
        .await
        .map_err(|error| files::error(&access.node, &access.server, error))?;

    Ok(Json(entries))
}

/// Writing a file needs `file.update` when it's there already, and `file.create` when it isn't.
async fn authorize_write(access: &ClientServer, file: &str) -> laravel::Result<()> {
    if !access.can(Permission::FileCreate) && !access.can(Permission::FileUpdate) {
        return Err(laravel::abort(403));
    }
    let path = normalize(file);
    let Some((directory, name)) = path.rsplit_once('/') else {
        return access.authorize(Permission::FileUpdate);
    };
    let directory = if directory.is_empty() { "/" } else { directory };

    let exists = match files::list(&access.node, &access.server, directory).await {
        Ok(entries) => entries.iter().any(|entry| entry.name == name),
        Err(laravel::http::client::Error::Status(response)) if response.status() == 404 => false,
        Err(error) => return Err(files::error(&access.node, &access.server, error)),
    };
    access.authorize(if exists {
        Permission::FileUpdate
    } else {
        Permission::FileCreate
    })
}

/// `file` with `.` and `..` resolved, as an absolute path. Wings resolves paths the same way, and refuses any that
/// leave the server's directory.
fn normalize(file: &str) -> String {
    let mut segments: Vec<&str> = Vec::new();
    for segment in file.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            segment => segments.push(segment),
        }
    }
    format!("/{}", segments.join("/"))
}

#[cfg(test)]
mod tests {
    use super::normalize;

    #[test]
    fn normalizes_paths() {
        assert_eq!(normalize("server.properties"), "/server.properties");
        assert_eq!(normalize("/config/./paper.yml"), "/config/paper.yml");
        assert_eq!(normalize("/config/../eula.txt"), "/eula.txt");
        assert_eq!(normalize("/../../etc/passwd"), "/etc/passwd");
        assert_eq!(normalize("/"), "/");
    }
}
