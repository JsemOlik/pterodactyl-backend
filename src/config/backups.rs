use laravel::config::Section;

use crate::models::BackupDisk;

/// Where backups are kept, and how often they may be made. The variable names are the PHP panel's, so an existing
/// `.env` keeps working.
#[derive(Debug, Clone, Section)]
pub struct Backups {
    /// `wings` keeps archives on the server's node, `s3` uploads them to the bucket below.
    #[env("APP_BACKUP_DRIVER", default = "wings")]
    pub driver: String,
    /// How many backups a server may start within `throttle_period` seconds.
    #[env("BACKUP_THROTTLE_LIMIT", default = 2)]
    pub throttle_limit: u32,
    /// The window for `throttle_limit`, in seconds. 0 turns the throttle off.
    #[env("BACKUP_THROTTLE_PERIOD", default = 600)]
    pub throttle_period: i64,

    #[env("AWS_BACKUPS_BUCKET")]
    pub s3_bucket: Option<String>,
    #[env("AWS_DEFAULT_REGION", default = "us-east-1")]
    pub s3_region: String,
    #[env("AWS_ACCESS_KEY_ID")]
    pub s3_key: Option<String>,
    #[env("AWS_SECRET_ACCESS_KEY")]
    pub s3_secret: Option<String>,
    #[env("AWS_SESSION_TOKEN")]
    pub s3_session_token: Option<String>,
    /// For S3-compatible stores like MinIO, R2 or B2. Amazon's own endpoint for the region otherwise.
    #[env("AWS_ENDPOINT")]
    pub s3_endpoint: Option<String>,
    /// `https://endpoint/bucket/key` rather than `https://bucket.endpoint/key`. MinIO needs it.
    #[env("AWS_BACKUPS_USE_PATH_STYLE_ENDPOINT", default = false)]
    pub s3_path_style: bool,
    #[env("AWS_BACKUPS_STORAGE_CLASS")]
    pub s3_storage_class: Option<String>,
    /// The size of each part Wings uploads, in bytes. S3 allows 5 MiB to 5 GiB.
    #[env("BACKUP_MAX_PART_SIZE", default = 5_368_709_120)]
    pub s3_part_size: u64,
    /// How long Wings' upload URLs stay valid, in minutes.
    #[env("BACKUP_PRESIGNED_URL_LIFESPAN", default = 60)]
    pub s3_url_lifespan: i64,
}

impl Backups {
    /// Where new backups go.
    pub fn disk(&self) -> BackupDisk {
        if self.driver.eq_ignore_ascii_case("s3") {
            BackupDisk::S3
        } else {
            BackupDisk::Wings
        }
    }
}
