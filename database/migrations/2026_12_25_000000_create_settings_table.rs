use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("settings", |table| {
            table.id();
            // A group of settings, like `general` or `mail`, saved together as one JSON object.
            table.string("key").length(64).unique();
            table.jsonb("value").default("{}");
            table.timestamps();
        })
        .await
}
