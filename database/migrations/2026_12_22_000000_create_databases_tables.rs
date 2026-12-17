use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    // MySQL or MariaDB servers the panel makes databases on for servers.
    tx.schema()
        .create("database_hosts", |table| {
            table.id();
            table.string("name").length(191);
            table.string("host").length(191);
            table.integer("port");
            // An account that may create databases and users, and grant on them.
            table.string("username").length(32);
            table.text("password");
            // Servers on this node get their databases here first. None makes it a host for any node.
            table.foreign_id("node_id").nullable().constrained().null_on_delete();
            table.timestamps();
        })
        .await?;

    tx.schema()
        .create("databases", |table| {
            table.id();
            table.foreign_id("server_id").constrained().cascade_on_delete();
            // A host with databases can't be deleted.
            table.foreign_id("database_host_id").constrained().restrict_on_delete();
            // The database's name on the host, `s{server_id}_{name}`.
            table.string("database").length(48);
            table.string("username").length(32);
            // Where the user may connect from, as MySQL writes it: `%`, an address, or a pattern like `10.0.0.%`.
            table.string("remote").length(191).default("%");
            table.text("password");
            // Connections the user may hold at once; none means no limit.
            table.integer("max_connections").nullable();
            table.timestamps();

            table.unique(["database_host_id", "database"]);
            table.unique(["database_host_id", "username"]);
        })
        .await
}
