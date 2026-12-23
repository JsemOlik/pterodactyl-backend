use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("servers", |table| {
            // Whether the panel may type a command into the console every few minutes to measure the TPS.
            table.boolean("record_tps").default(false);
        })
        .await?;
    tx.schema()
        .alter("server_stats", |table| {
            // The lowest TPS measured. Empty when nothing was.
            table.double("tps").nullable();
        })
        .await
}
