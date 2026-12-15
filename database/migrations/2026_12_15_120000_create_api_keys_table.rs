use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("api_keys", |table| {
            table.id();
            table.foreign_id("user_id").constrained().cascade_on_delete();
            // The public half of the token, like `ptlc_Ab12Cd34Ef5`, used to find the key.
            table.string("identifier").length(16).unique();
            table.string("token_hash").length(64);
            table.string("description").length(500);
            // IPs and CIDR ranges the key works from. Empty means anywhere.
            table.jsonb("allowed_ips");
            table.timestamp("last_used_at").nullable();
            table.timestamp("expires_at").nullable();
            table.timestamps();
        })
        .await
}
