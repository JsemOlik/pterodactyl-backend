use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("server_addons", |table| {
            // What it was installed for, or last checked for.
            table.string("loader").length(16).nullable();
            table.string("game_version").length(32).nullable();
            // The newer version the last check found. Empty when there's none.
            table.string("latest_version_id").length(64).nullable();
            table.text("latest_version_name").nullable();
            // Names of what that version needs and the installed one didn't.
            table.jsonb("latest_needs").nullable();
            table.timestamp("checked_at").nullable();
        })
        .await?;
    tx.schema()
        .alter("server_modpacks", |table| {
            table.string("latest_version_id").length(64).nullable();
            table.text("latest_version_name").nullable();
            table.timestamp("checked_at").nullable();
        })
        .await
}
