use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    // Servers moving between nodes. One without `successful` is still going.
    tx.schema()
        .create("server_transfers", |table| {
            table.id();
            table.foreign_id("server_id").constrained().cascade_on_delete();
            table.foreign_id("old_node_id").references("nodes").cascade_on_delete();
            table.foreign_id("new_node_id").references("nodes").cascade_on_delete();
            // Allocations aren't constrained: one may be deleted once the transfer is over.
            table.foreign_id("old_allocation_id");
            table.foreign_id("new_allocation_id");
            table.jsonb("old_additional_allocation_ids").default("[]");
            table.jsonb("new_additional_allocation_ids").default("[]");
            table.boolean("successful").nullable();
            table.timestamps();

            table.index(["server_id", "successful"]);
        })
        .await
}
