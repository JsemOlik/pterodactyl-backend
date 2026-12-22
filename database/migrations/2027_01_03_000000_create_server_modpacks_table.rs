use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("server_modpacks", |table| {
            table.id();
            table.foreign_id("server_id").unique().constrained().cascade_on_delete();
            // Written to the server once the install is through, which is how the panel knows it worked.
            table.uuid("install_id");
            table.string("provider").length(32);
            table.string("project_id").length(64);
            table.string("version_id").length(64);
            table.text("version_name");
            table.text("name");
            table.text("icon_url").nullable();
            table.text("page_url");
            table.string("game_version").length(32);
            table.string("loader").length(16);
            table.string("loader_version").length(64);
            // Mods the author only lets people download from the site itself.
            table.jsonb("missing");
            table.string("container");
            table.text("script");
            table.string("keep").length(16);
            // What the server used before, to go back to.
            table.text("previous_startup");
            table.string("previous_image");
            table.timestamps();
        })
        .await
}
