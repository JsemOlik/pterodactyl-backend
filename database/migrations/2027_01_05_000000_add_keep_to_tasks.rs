use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("tasks", |table| {
            // For a backup task: how many of its own backups stay. Without it only the server's limit counts.
            table.integer("keep").nullable();
        })
        .await?;
    tx.schema()
        .alter("backups", |table| {
            // The task that made it. Empty for one made by hand, or when the task is gone.
            table.foreign_id("task_id").nullable().constrained().null_on_delete();
        })
        .await
}
