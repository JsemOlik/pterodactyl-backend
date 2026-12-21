use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("server_stats", |table| {
            table.foreign_id("server_id").constrained().cascade_on_delete();
            // How many seconds the row covers: one minute, or a longer stretch that adds up many of those.
            table.integer("resolution");
            // The start of what it covers.
            table.timestamp("at");
            // How many minutes were recorded, to weigh the averages by.
            table.integer("samples");
            table.double("cpu");
            table.double("cpu_peak");
            table.big_integer("memory");
            table.big_integer("memory_peak");
            table.big_integer("disk");
            // Bytes per second.
            table.double("rx");
            table.double("tx");
            // Wings' running totals, which the next minute's rate is worked out from.
            table.big_integer("rx_total");
            table.big_integer("tx_total");
            // The most players seen, for games that report them.
            table.integer("players").nullable();

            table.primary(["server_id", "resolution", "at"]);
            table.index(["resolution", "at"]);
        })
        .await
}
