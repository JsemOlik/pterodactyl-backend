use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("eggs", |table| {
            // One of the panel's built-in game icons, shown for servers without their own.
            table.string("icon").length(32).nullable();
        })
        .await
}
