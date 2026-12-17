use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("backups", |table| {
            table.id();
            table.foreign_id("server_id").constrained().cascade_on_delete();
            table.uuid("uuid").unique();
            table.string("name");
            // Paths Wings leaves out, in `.pteroignore` syntax.
            table.jsonb("ignored_files").default("[]");
            // Where the archive is stored: `wings` (on the node) or `s3`.
            table.string("disk").default("wings");
            table.boolean("is_successful").default(false);
            table.boolean("is_locked").default(false);
            // `sha1:…`, as Wings reports it.
            table.string("checksum").nullable();
            table.big_integer("bytes").default(0);
            // The S3 multipart upload Wings is writing to.
            table.string("upload_id").nullable();
            table.timestamp("completed_at").nullable();
            table.timestamps();

            table.index(["server_id", "created_at"]);
        })
        .await
}
