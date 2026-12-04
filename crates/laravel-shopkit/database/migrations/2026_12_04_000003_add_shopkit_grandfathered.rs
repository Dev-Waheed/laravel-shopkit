use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("shopkit_shops", |table| {
            table.boolean("grandfathered").default(false);
        })
        .await
}
