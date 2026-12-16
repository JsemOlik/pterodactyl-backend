use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("servers", |table| {
            table.id();
            // Wings only accepts version 4 UUIDs.
            table.uuid("uuid").unique();
            // The UUID's first eight characters, used in SFTP usernames and short links.
            table.string("short_id").length(8).unique();
            table.string("external_id").length(191).nullable().unique();
            table.foreign_id("node_id").constrained().restrict_on_delete();
            table.foreign_id("owner_id").references("users").restrict_on_delete();
            table.foreign_id("egg_id").constrained().restrict_on_delete();
            // The primary allocation; additional ones point back through `allocations.server_id`.
            table.foreign_id("allocation_id").unique().constrained().restrict_on_delete();
            table.string("name").length(191);
            table.text("description").default("");
            // Empty once the server is installed and running normally.
            table.string("status").length(32).nullable();
            table.boolean("skip_scripts").default(false);
            // MiB; 0 is unlimited. Swap is -1 for unlimited.
            table.big_integer("memory");
            table.big_integer("swap").default(0);
            table.big_integer("disk");
            table.integer("io").default(500);
            // Percent of one thread; 0 is unlimited.
            table.integer("cpu").default(0);
            table.string("threads").length(191).nullable();
            table.boolean("oom_disabled").default(true);
            table.text("startup");
            table.string("image").length(191);
            table.integer("allocation_limit").default(0);
            table.integer("database_limit").default(0);
            table.integer("backup_limit").default(0);
            table.timestamp("installed_at").nullable();
            table.timestamps();
        })
        .await?;

    tx.schema()
        .alter("allocations", |table| {
            table.foreign(["server_id"]).references("servers", ["id"]).null_on_delete();
        })
        .await?;

    tx.schema()
        .create("server_variables", |table| {
            table.id();
            table.foreign_id("server_id").constrained().cascade_on_delete();
            table.foreign_id("variable_id").references("egg_variables").cascade_on_delete();
            table.text("value").default("");
            table.timestamps();

            table.unique(["server_id", "variable_id"]);
        })
        .await?;

    tx.schema()
        .create("mount_server", |table| {
            table.foreign_id("mount_id").constrained().cascade_on_delete();
            table.foreign_id("server_id").constrained().cascade_on_delete();

            table.unique(["mount_id", "server_id"]);
        })
        .await
}
