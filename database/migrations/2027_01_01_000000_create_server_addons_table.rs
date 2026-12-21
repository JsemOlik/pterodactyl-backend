use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("server_addons", |table| {
            table.id();
            table.foreign_id("server_id").constrained().cascade_on_delete();
            // The site it came from, and its ids there.
            table.string("provider").length(32);
            table.string("project_id").length(64);
            table.string("version_id").length(64);
            table.text("version_name");
            table.text("name");
            table.text("icon_url").nullable();
            table.text("page_url");
            table.string("folder").length(16);
            table.string("file");
            table.timestamps();

            table.unique(["server_id", "provider", "project_id"]);
            table.unique(["server_id", "folder", "file"]);
        })
        .await
}
