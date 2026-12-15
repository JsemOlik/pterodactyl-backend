use laravel::model::{BelongsToMany, Faker, IntoCreate, create, factory, model};
use laravel::str::Uuid;
use laravel::time::Timestamp;

use crate::models::{Egg, Node};

/// Where Wings keeps its token and configuration. Never mountable, nor anything in it.
const PROTECTED_SOURCES: &[&str] = &["/etc/pterodactyl"];
/// Where Wings keeps server files. Can't be mounted whole; one server's directory may be.
const VOLUME_SOURCES: &[&str] = &["/var/lib/pterodactyl/volumes", "/srv/daemon-data"];
/// The server's own files inside its container.
const CONTAINER_HOME: &str = "/home/container";

/// A directory on a node that servers can see inside their containers.
#[model]
pub struct Mount {
    pub id: u64,
    pub uuid: Uuid,
    pub name: String,
    pub description: Option<String>,
    pub source: String,
    pub target: String,
    #[default]
    pub read_only: bool,
    #[default]
    pub user_mountable: bool,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    #[belongs_to_many]
    pub eggs: BelongsToMany<Egg>,
    #[belongs_to_many]
    pub nodes: BelongsToMany<Node>,
}

/// An absolute path with `.`, `..` and repeated or trailing slashes resolved. `None` for a relative path, or one
/// that climbs above `/`.
pub fn normalize_path(path: &str) -> Option<String> {
    let path = path.trim();
    if !path.starts_with('/') {
        return None;
    }

    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }

    Some(format!("/{}", parts.join("/")))
}

/// Whether `path` is `other` or inside it. Both must be normalized.
fn within(path: &str, other: &str) -> bool {
    path == other || other == "/" || path.starts_with(&format!("{other}/"))
}

impl Mount {
    /// The normalized source, or why it can't be mounted.
    pub fn check_source(source: &str) -> Result<String, String> {
        let source = normalize_path(source).ok_or("Enter an absolute path, like /mnt/shared.")?;

        for protected in PROTECTED_SOURCES {
            if within(&source, protected) || within(protected, &source) {
                return Err(format!("{source} would expose {protected}, which holds Wings' token."));
            }
        }
        for volumes in VOLUME_SOURCES {
            if within(volumes, &source) {
                return Err(format!("{source} would expose every server's files in {volumes}."));
            }
        }

        Ok(source)
    }

    /// The normalized target, or why servers can't have it.
    pub fn check_target(target: &str) -> Result<String, String> {
        let target = normalize_path(target).ok_or("Enter an absolute path, like /mnt/shared.")?;
        if within(CONTAINER_HOME, &target) {
            return Err(format!(
                "{target} would hide the server's own files in {CONTAINER_HOME}."
            ));
        }

        Ok(target)
    }
}

#[factory(Mount)]
pub struct MountFactory;

impl MountFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<Mount> {
        let name = fake.unique().word();

        create!(Mount {
            uuid: laravel::str::uuid(),
            source: format!("/mnt/{name}"),
            target: format!("/mnt/{name}"),
            name,
        })
    }
}
