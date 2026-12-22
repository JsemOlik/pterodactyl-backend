use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("users", |table| {
            // Which emails they want. Every kind until they change something.
            table.jsonb("alerts").nullable();
        })
        .await?;
    // How each server was the last time the scheduler looked.
    tx.schema()
        .create("server_watches", |table| {
            table.foreign_id("server_id").primary().constrained().cascade_on_delete();
            table.boolean("running");
            table.big_integer("uptime");
            table.timestamp("seen_at");
            // It stopped then, and it isn't clear yet whether someone asked it to.
            table.timestamp("stopped_at").nullable();
            table.timestamp("alerted_at").nullable();
            table.boolean("disk_full");
        })
        .await?;
    // Nodes that don't answer.
    tx.schema()
        .create("node_watches", |table| {
            table.foreign_id("node_id").primary().constrained().cascade_on_delete();
            table.timestamp("unreachable_since");
            table.boolean("alerted").default(false);
        })
        .await
}
