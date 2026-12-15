use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("deploy_keys", |table| {
            table.id();
            table.foreign_id("node_id").constrained().cascade_on_delete();
            table.foreign_id("user_id").constrained().cascade_on_delete();
            table.string("identifier").length(16).unique();
            table.string("token_hash").length(64);
            table.timestamp("expires_at");
            table.timestamps();
        })
        .await
}
