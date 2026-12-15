use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("allocations", |table| {
            table.id();
            table.foreign_id("node_id").constrained().cascade_on_delete();
            table.ip_address("ip");
            // A hostname or address shown to players instead of `ip`, like `play.example.com`.
            table.string("ip_alias").length(255).nullable();
            table.integer("port");
            // Gets its foreign key with the servers table.
            table.big_integer("server_id").nullable().index();
            table.string("notes").length(256).nullable();
            table.timestamps();

            table.unique(["node_id", "ip", "port"]);
        })
        .await
}
