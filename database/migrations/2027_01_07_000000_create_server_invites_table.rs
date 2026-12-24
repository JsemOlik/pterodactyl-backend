use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("server_invites", |table| {
            table.id();
            table.foreign_id("server_id").constrained().cascade_on_delete();
            // Whoever made the link. It never gives more than they have.
            table.foreign_id("user_id").constrained().cascade_on_delete();
            table.string("token_hash").unique();
            // Permission keys, like `["control.console", "file.read"]`.
            table.jsonb("permissions");
            table.integer("max_uses");
            table.integer("uses").default(0);
            table.timestamp("expires_at").index();
            table.timestamps();

            table.index(["server_id"]);
        })
        .await
}
