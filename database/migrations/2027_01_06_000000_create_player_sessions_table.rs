use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("player_sessions", |table| {
            table.id();
            table.foreign_id("server_id").constrained().cascade_on_delete();
            table.string("name");
            table.timestamp("joined_at");
            // The last minute they were seen in.
            table.timestamp("seen_at");

            table.index(["server_id", "name", "seen_at"]);
            table.index(["seen_at"]);
        })
        .await
}
