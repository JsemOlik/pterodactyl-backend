use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("users", |table| {
            table.text("totp_secret").nullable();
            table.timestamp("totp_enabled_at").nullable();
            // The last TOTP step accepted, so a code can't be replayed within its window.
            table.big_integer("totp_last_step").nullable();
        })
        .await?;

    tx.schema()
        .create("recovery_codes", |table| {
            table.id();
            table.foreign_id("user_id").constrained().cascade_on_delete();
            table.string("code_hash").length(64);
            table.timestamp("used_at").nullable();
            table.timestamps();

            table.index(["user_id", "code_hash"]);
        })
        .await
}
