use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("activity_logs", |table| {
            table.id();
            // Groups the entries one action produced, like a bulk file delete.
            table.uuid("batch").nullable();
            table.string("event").index();
            table.ip_address("ip");
            table.text("description").nullable();
            table.foreign_id("actor_id").nullable().references("users").null_on_delete();
            table.jsonb("properties");
            table.timestamp("created_at").use_current().index();
        })
        .await?;

    tx.schema()
        .create("activity_log_subjects", |table| {
            table.id();
            table.foreign_id("activity_log_id").constrained().cascade_on_delete();
            // What the entry is about: `user` or `server` today, keyed by that record's id.
            table.string("subject_type");
            table.big_integer("subject_id");

            table.index(["subject_type", "subject_id"]);
        })
        .await
}
