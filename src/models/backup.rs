use laravel::db::Json;
use laravel::model::{BelongsTo, Faker, IntoCreate, create, factory, model};
use laravel::prelude::*;
use laravel::str::Uuid;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::models::Server;

/// Where a backup's archive is kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum BackupDisk {
    /// On the node, next to the server. Wings serves the downloads.
    Wings,
    /// In an S3-compatible bucket.
    S3,
}

impl BackupDisk {
    /// The adapter name Wings uses.
    pub fn adapter(self) -> &'static str {
        match self {
            Self::Wings => "wings",
            Self::S3 => "s3",
        }
    }
}

/// An archive of a server's files. Wings makes it in the background and reports back when it's done.
#[model]
pub struct Backup {
    pub id: u64,
    pub server_id: u64,
    pub uuid: Uuid,
    pub name: String,
    #[default]
    pub ignored_files: Json<Vec<String>>,
    pub disk: BackupDisk,
    #[default]
    pub is_successful: bool,
    #[default]
    pub is_locked: bool,
    pub checksum: Option<String>,
    #[default]
    pub bytes: i64,
    pub upload_id: Option<String>,
    /// The scheduled task that made it.
    pub task_id: Option<u64>,
    pub completed_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    #[belongs_to]
    pub server: BelongsTo<Server>,
}

impl Backup {
    /// Where an S3 backup's archive is kept in the bucket: `{server}/{backup}.tar.gz`, like the PHP panel.
    pub fn object_key(&self, server: &Server) -> String {
        format!("{}/{}.tar.gz", server.uuid, self.uuid)
    }

    /// Wings hasn't reported back yet.
    pub fn is_pending(&self) -> bool {
        self.completed_at.is_none()
    }

    /// Finished and usable: it can be downloaded and restored.
    pub fn is_complete(&self) -> bool {
        self.completed_at.is_some() && self.is_successful
    }

    pub fn is_failed(&self) -> bool {
        self.completed_at.is_some() && !self.is_successful
    }
}

#[factory(Backup)]
pub struct BackupFactory;

impl BackupFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<Backup> {
        create!(Backup {
            server: Server::factory(),
            uuid: laravel::str::uuid(),
            name: fake.words(2),
            disk: BackupDisk::Wings,
            is_successful: true,
            checksum: Some("sha1:0123456789abcdef".to_owned()),
            bytes: 1_048_576i64,
            completed_at: Some(Timestamp::now()),
        })
    }
}
