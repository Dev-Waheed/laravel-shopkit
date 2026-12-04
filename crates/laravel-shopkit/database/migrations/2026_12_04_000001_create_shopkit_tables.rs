use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("shopkit_shops", |table| {
            table.id();
            table.string("domain").unique();
            table.string("status");
            table.big_integer("installed_at").nullable();
            table.big_integer("uninstalled_at").nullable();
            table.big_integer("redacted_at").nullable();
            table.timestamps();
        })
        .await?;

    tx.schema()
        .create("shopkit_offline_tokens", |table| {
            table.id();
            table.string("shop_domain").unique();
            table.text("access_token");
            table.big_integer("access_expires_at").nullable();
            table.text("refresh_token").nullable();
            table.big_integer("refresh_expires_at").nullable();
            table.text("scopes");
            table.big_integer("version");
            table.timestamps();
        })
        .await?;

    tx.schema()
        .create("shopkit_online_tokens", |table| {
            table.id();
            table.string("shop_domain");
            table.string("user_id");
            table.text("access_token");
            table.big_integer("expires_at");
            table.text("scopes");
            table.timestamps();
            table.unique(["shop_domain", "user_id"]);
        })
        .await?;

    tx.schema()
        .create("shopkit_webhook_receipts", |table| {
            table.id();
            table.string("webhook_id").unique();
            table.string("event_id").nullable();
            table.string("topic");
            table.string("shop_domain").index();
            table.string("status");
            table.big_integer("received_at");
            table.big_integer("processed_at").nullable();
        })
        .await
}
