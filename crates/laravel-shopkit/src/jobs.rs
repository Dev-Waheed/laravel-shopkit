//! Queued work.

use laravel::container::Inject;
use laravel::queue::{Queueable, job};
use serde_json::Value;
use shopkit_core::shop::ShopDomain;

use crate::service::{ShopKit, WebhookEvent};
use crate::store::mark_receipt;

/// Runs the application's handlers for one webhook delivery.
#[derive(Queueable)]
pub struct ProcessWebhook {
    /// Topic.
    pub topic: String,
    /// Shop domain, from the verified delivery.
    pub shop: String,
    /// Delivery ID.
    pub webhook_id: String,
    /// Event ID.
    pub event_id: Option<String>,
    /// Payload.
    pub payload: Value,
}

#[job(name = "shopkit.process_webhook")]
impl ProcessWebhook {
    async fn handle(self, shopkit: Inject<ShopKit>) -> laravel::Result<()> {
        let shop = ShopDomain::parse(&self.shop).map_err(|e| laravel::abort_with(500, e.to_string()))?;
        let webhook_id = self.webhook_id.clone();
        let event = WebhookEvent {
            topic: self.topic,
            shop,
            webhook_id: self.webhook_id,
            event_id: self.event_id,
            payload: self.payload,
        };
        match shopkit.hooks.run_webhook(event).await {
            Ok(()) => mark_receipt(&webhook_id, "processed").await,
            Err(error) => {
                mark_receipt(&webhook_id, "failed").await.ok();
                Err(error)
            }
        }
    }
}

/// Renews one shop's expiring token if its refresh token is close to expiring.
#[derive(Queueable)]
pub struct RenewShopToken {
    /// Shop domain.
    pub shop: String,
    /// Renew when the refresh token expires within this many days.
    pub days: i64,
}

#[job(name = "shopkit.renew_shop_token")]
impl RenewShopToken {
    async fn handle(self, shopkit: Inject<ShopKit>) -> laravel::Result<()> {
        let shop = ShopDomain::parse(&self.shop).map_err(|e| laravel::abort_with(500, e.to_string()))?;
        shopkit
            .tokens()
            .renew_if_dormant(&shop, self.days * 86_400)
            .await
            .map_err(|e| laravel::abort_with(500, e.to_string()))?;
        Ok(())
    }
}

/// Moves one shop from a legacy token to an expiring one.
#[derive(Queueable)]
pub struct MigrateShopToken {
    /// Shop domain.
    pub shop: String,
}

#[job(name = "shopkit.migrate_shop_token")]
impl MigrateShopToken {
    async fn handle(self, shopkit: Inject<ShopKit>) -> laravel::Result<()> {
        let shop = ShopDomain::parse(&self.shop).map_err(|e| laravel::abort_with(500, e.to_string()))?;
        shopkit.tokens().migrate_legacy(&shop).await.map_err(|e| laravel::abort_with(500, e.to_string()))?;
        Ok(())
    }
}

/// A new install's slow work: `on_install` hooks, per-shop webhook registration and the
/// web pixel. Queued by the first request that exchanges the shop's token. Failures are
/// logged and the job is not retried, so hooks run once.
#[derive(Queueable)]
pub struct FinishInstall {
    /// Shop domain, from the verified session token.
    pub shop: String,
}

#[job(name = "shopkit.finish_install")]
impl FinishInstall {
    async fn handle(self, shopkit: Inject<ShopKit>) -> laravel::Result<()> {
        let shop = ShopDomain::parse(&self.shop).map_err(|e| laravel::abort_with(500, e.to_string()))?;
        crate::install::finish_install(&shopkit, &shop).await;
        Ok(())
    }
}

/// Moves one shop's per-shop webhook subscriptions to the current webhook URL.
#[derive(Queueable)]
pub struct SyncWebhooks {
    /// Shop domain, from the verified session token.
    pub shop: String,
}

#[job(name = "shopkit.sync_webhooks")]
impl SyncWebhooks {
    async fn handle(self, shopkit: Inject<ShopKit>) -> laravel::Result<()> {
        let shop = ShopDomain::parse(&self.shop).map_err(|e| laravel::abort_with(500, e.to_string()))?;
        crate::install::register_webhooks(&shopkit, &shop).await;
        Ok(())
    }
}
