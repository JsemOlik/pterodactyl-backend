use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("subusers", |table| {
            table.id();
            table.foreign_id("user_id").constrained().cascade_on_delete();
            table.foreign_id("server_id").constrained().cascade_on_delete();
            // Permission keys, like `["control.console", "file.read"]`.
            table.jsonb("permissions");
            table.timestamps();

            table.unique(["user_id", "server_id"]);
        })
        .await
}
