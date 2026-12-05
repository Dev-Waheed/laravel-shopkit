use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("shopkit_legacy_token_backups", |table| {
            table.id();
            table.string("shop_domain").unique();
            table.text("access_token");
            table.big_integer("backed_up_at");
        })
        .await?;
    Ok(())
}
