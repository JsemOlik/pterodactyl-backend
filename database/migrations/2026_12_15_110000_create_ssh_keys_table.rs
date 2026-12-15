use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("ssh_keys", |table| {
            table.id();
            table.foreign_id("user_id").constrained().cascade_on_delete();
            table.string("name");
            // OpenSSH's SHA256 fingerprint without the `SHA256:` prefix, which is what the old panel stored.
            table.string("fingerprint");
            table.text("public_key");
            table.timestamps();

            table.unique(["user_id", "fingerprint"]);
        })
        .await
}
