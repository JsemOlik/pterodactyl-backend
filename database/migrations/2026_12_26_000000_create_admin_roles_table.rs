use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("admin_roles", |table| {
            table.id();
            table.string("name").length(64).unique();
            table.string("description").length(191).nullable();
            // Each admin area's access (`none`, `read` or `write`), and whether every server can be opened.
            table.jsonb("permissions").default("{}");
            table.timestamps();
        })
        .await?;

    tx.schema()
        .create("admin_role_user", |table| {
            table.foreign_id("admin_role_id").constrained().cascade_on_delete();
            table.foreign_id("user_id").constrained().cascade_on_delete();

            table.unique(["admin_role_id", "user_id"]);
        })
        .await
}
