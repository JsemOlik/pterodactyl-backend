use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("node_stats", |table| {
            table.foreign_id("node_id").constrained().cascade_on_delete();
            // As in server_stats: how many seconds the row covers, its start, and how many minutes were recorded.
            table.integer("resolution");
            table.timestamp("at");
            table.integer("samples");
            // All of the node's servers together.
            table.double("cpu");
            table.double("cpu_peak");
            table.big_integer("memory");
            table.big_integer("memory_peak");
            table.big_integer("disk");
            // The most that ran at once.
            table.integer("running");

            table.primary(["node_id", "resolution", "at"]);
            table.index(["resolution", "at"]);
        })
        .await
}
