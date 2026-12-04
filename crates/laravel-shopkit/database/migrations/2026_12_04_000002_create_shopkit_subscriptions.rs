use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("shopkit_subscriptions", |table| {
            table.id();
            table.string("shop_domain").index();
            table.string("charge_id").unique();
            table.string("kind");
            table.string("name");
            table.string("status");
            table.boolean("test").default(false);
            table.big_integer("synced_at");
        })
        .await
}
