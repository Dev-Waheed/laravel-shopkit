use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("shopkit_shops", |table| {
            table.big_integer("trial_started_at").nullable();
        })
        .await
}
