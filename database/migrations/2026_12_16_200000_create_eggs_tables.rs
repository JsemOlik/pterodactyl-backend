use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("tags", |table| {
            table.id();
            table.string("name").length(64);
            table.string("slug").length(64).unique();
            table.string("color").length(32).nullable();
            table.timestamps();
        })
        .await?;

    tx.schema()
        .create("eggs", |table| {
            table.id();
            table.uuid("uuid").unique();
            // What the egg runs. Only game servers for now; other workloads come later.
            table.string("kind").length(32).default("game");
            table.string("author").length(191);
            table.string("name").length(191);
            table.text("description").nullable();
            table.jsonb("features");
            // An ordered list of `{name, image}`; the first is the default.
            table.jsonb("docker_images");
            table.jsonb("file_denylist");
            table.text("update_url").nullable();
            table.text("startup");
            // Inherited configuration (`config_from`) is copied in when an egg is imported.
            table.jsonb("config_files");
            table.jsonb("config_startup");
            table.jsonb("config_logs");
            table.string("config_stop").length(191).nullable();
            table.text("script_install").nullable();
            table.string("script_entry").length(191).default("ash");
            table.string("script_container").length(191).default("alpine:3.4");
            table.boolean("script_is_privileged").default(true);
            table.boolean("force_outgoing_ip").default(false);
            table.timestamps();
        })
        .await?;

    tx.schema()
        .create("egg_tag", |table| {
            table.foreign_id("egg_id").constrained().cascade_on_delete();
            table.foreign_id("tag_id").constrained().cascade_on_delete();

            table.unique(["egg_id", "tag_id"]);
        })
        .await?;

    tx.schema()
        .create("egg_variables", |table| {
            table.id();
            table.foreign_id("egg_id").constrained().cascade_on_delete();
            table.string("name").length(191);
            table.text("description").default("");
            table.string("env_variable").length(191);
            table.text("default_value").default("");
            table.boolean("user_viewable").default(false);
            table.boolean("user_editable").default(false);
            // Laravel-style validation rules, like `required|string|max:20`, kept for compatibility with egg files.
            table.text("rules").default("");
            table.integer("sort_order").default(0);
            table.timestamps();

            table.unique(["egg_id", "env_variable"]);
        })
        .await
}
