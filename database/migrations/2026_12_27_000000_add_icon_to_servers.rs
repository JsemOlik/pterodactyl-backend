use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("servers", |table| {
            // The icon's file name under `server-icons` on the default disk, named after its contents.
            table.string("icon").length(64).nullable();
        })
        .await
}
