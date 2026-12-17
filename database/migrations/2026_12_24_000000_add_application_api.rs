use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("api_keys", |table| {
            // `account` keys (ptlc_) act as their owner; `application` keys (ptla_) reach /api/application.
            table.string("kind").length(16).default("account");
            // What an application key may do with each resource, like `{"servers": "write"}`.
            table.jsonb("scopes").default("{}");
        })
        .await?;

    tx.schema()
        .alter("users", |table| {
            // An ID another system, like a billing panel, knows the user by.
            table.string("external_id").length(191).nullable().unique();
        })
        .await?;

    tx.schema()
        .alter("tags", |table| {
            // The 1.x nest a tag was made from, which older tools still ask for.
            table.big_integer("legacy_nest_id").nullable().unique();
        })
        .await
}
