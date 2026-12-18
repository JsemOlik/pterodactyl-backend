use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("passkeys", |table| {
            table.id();
            table.foreign_id("user_id").constrained().cascade_on_delete();
            table.string("name").length(191);
            // Hex of the authenticator's credential ID: up to 1023 bytes.
            table.text("credential_id").unique();
            // The verified public key and signature counter, as webauthn-rs serializes them.
            table.jsonb("credential");
            table.timestamp("last_used_at").nullable();
            table.timestamps();
        })
        .await
}
