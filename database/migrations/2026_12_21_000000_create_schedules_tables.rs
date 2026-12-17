use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("schedules", |table| {
            table.id();
            table.foreign_id("server_id").constrained().cascade_on_delete();
            table.string("name");
            table.string("cron_minute").default("*");
            table.string("cron_hour").default("*");
            table.string("cron_day_of_month").default("*");
            table.string("cron_month").default("*");
            table.string("cron_day_of_week").default("*");
            table.boolean("is_active").default(true);
            // A run is under way: its tasks are queued one after another.
            table.boolean("is_processing").default(false);
            // Skip runs while the server is off.
            table.boolean("only_when_online").default(false);
            table.timestamp("last_run_at").nullable();
            table.timestamp("next_run_at").nullable();
            table.timestamps();

            table.index(["is_active", "is_processing", "next_run_at"]);
        })
        .await?;

    tx.schema()
        .create("tasks", |table| {
            table.id();
            table.foreign_id("schedule_id").constrained().cascade_on_delete();
            // The task's place in the run, from 1.
            table.integer("sequence_id");
            // `command`, `power` or `backup`.
            table.string("action");
            // The command, the power signal, or the backup's ignored files (one per line).
            table.text("payload").default("");
            // Seconds to wait after the previous task before running this one.
            table.integer("time_offset").default(0);
            table.boolean("is_queued").default(false);
            table.boolean("continue_on_failure").default(false);
            table.timestamps();

            table.index(["schedule_id", "sequence_id"]);
        })
        .await
}
