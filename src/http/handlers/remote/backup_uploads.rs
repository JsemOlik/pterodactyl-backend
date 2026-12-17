//! Where Wings uploads an S3 backup: one presigned URL per part.

use laravel::config::Section;
use laravel::model::update;
use laravel::prelude::*;
use laravel::validation::invalid;
use serde::Serialize;

use super::backups::find_on_node;
use crate::config::backups::Backups;
use crate::models::{BackupDisk, Node};
use crate::s3::{self, Bucket};

/// S3 takes at most this many parts in one upload.
const MAX_PARTS: u64 = 10_000;

#[laravel::query]
pub struct ArchiveSize {
    /// The archive's size in bytes.
    #[validate(min_value(1))]
    size: u64,
}

#[derive(Serialize)]
pub struct UploadUrls {
    parts: Vec<String>,
    part_size: u64,
}

/// Starts the backup's multipart upload, and hands Wings a URL for each part of an archive this big.
pub async fn show(
    Authenticated(node): Authenticated<Node>,
    backups: Section<Backups>,
    Params(uuid): Params<String>,
    Query(query): Query<ArchiveSize>,
) -> laravel::Result<Json<UploadUrls>> {
    let (mut backup, server) = find_on_node(&node, &uuid).await?;
    if backup.disk != BackupDisk::S3 {
        return Err(laravel::abort_with(409, "This backup isn't stored on S3."));
    }
    if !backup.is_pending() {
        return Err(laravel::abort_with(409, "This backup is already finished."));
    }
    let part_size = backups.s3_part_size.max(1);
    let count = query.size.div_ceil(part_size);
    if count > MAX_PARTS {
        invalid!(size => "The archive needs more than 10,000 parts. Raise BACKUP_MAX_PART_SIZE.");
    }

    let bucket = Bucket::from_config(&backups)?;
    let key = backup.object_key(&server);
    let upload_id = bucket.create_multipart_upload(&key).await.map_err(s3::error)?;
    if upload_id.is_empty() {
        return Err(laravel::abort_with(502, "The backup storage didn't start the upload."));
    }
    update!(backup {
        upload_id: Some(upload_id.clone())
    })
    .await?;

    let lifespan = backups.s3_url_lifespan.max(1) * 60;
    let parts = (1..=count)
        .map(|part| bucket.upload_part_url(&key, &upload_id, part, lifespan))
        .collect();

    Ok(Json(UploadUrls { parts, part_size }))
}
