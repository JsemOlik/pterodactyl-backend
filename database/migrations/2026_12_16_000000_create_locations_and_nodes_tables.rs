use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("locations", |table| {
            table.id();
            table.string("short").length(60).unique();
            table.string("long").length(191).nullable();
            table.timestamps();
        })
        .await?;

    tx.schema()
        .create("nodes", |table| {
            table.id();
            table.uuid("uuid").unique();
            table.foreign_id("location_id").constrained();
            table.string("name").length(100);
            table.text("description").nullable();
            table.boolean("public").default(true);
            table.string("fqdn").length(191);
            table.string("scheme").length(5).default("https");
            table.boolean("behind_proxy").default(false);
            table.boolean("maintenance_mode").default(false);
            // Megabytes. An overallocation of -1 turns the limit off; otherwise it's a percentage on top.
            table.big_integer("memory");
            table.integer("memory_overallocate").default(0);
            table.big_integer("disk");
            table.integer("disk_overallocate").default(0);
            table.integer("upload_size").default(100);
            // Wings authenticates to the panel with `{daemon_token_id}.{daemon_token}`; the token is encrypted.
            table.string("daemon_token_id").length(16).unique();
            table.text("daemon_token");
            table.integer("daemon_listen").default(8080);
            table.integer("daemon_sftp").default(2022);
            table.string("daemon_base").length(191).default("/var/lib/pterodactyl/volumes");
            table.timestamps();
        })
        .await
}
