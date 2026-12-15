use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("mounts", |table| {
            table.id();
            table.uuid("uuid").unique();
            table.string("name").length(64).unique();
            table.string("description").length(191).nullable();
            // A directory on the node, and where it appears inside the server's container.
            table.string("source").length(191);
            table.string("target").length(191);
            table.boolean("read_only").default(false);
            // Server owners may add it to their own servers.
            table.boolean("user_mountable").default(false);
            table.timestamps();
        })
        .await?;

    tx.schema()
        .create("egg_mount", |table| {
            table.foreign_id("egg_id").constrained().cascade_on_delete();
            table.foreign_id("mount_id").constrained().cascade_on_delete();

            table.unique(["egg_id", "mount_id"]);
        })
        .await?;

    tx.schema()
        .create("mount_node", |table| {
            table.foreign_id("mount_id").constrained().cascade_on_delete();
            table.foreign_id("node_id").constrained().cascade_on_delete();

            table.unique(["mount_id", "node_id"]);
        })
        .await
}
