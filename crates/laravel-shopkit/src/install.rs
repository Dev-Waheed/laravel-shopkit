//! What happens when a shop gets its first token.

use shopkit_core::shop::ShopDomain;
use shopkit_core::webhooks::register_subscriptions;

use crate::jobs::{FinishInstall, SyncWebhooks};
use crate::service::{InstallEvent, ShopKit};
use crate::store::set_shop_status;

/// Records the install, then queues the slow part ([`finish_install`]) so the merchant's
/// first page load does not wait for it. Failures are logged, not returned: the merchant
/// has already approved the install.
pub(crate) async fn after_install(shopkit: &ShopKit, shop: &ShopDomain) {
    if let Err(error) = set_shop_status(shop, "installed").await {
        tracing::error!(%error, %shop, "could not record the install");
    }
    if let Err(error) = (FinishInstall { shop: shop.as_str().to_owned() }).dispatch().await {
        tracing::error!(%error, %shop, "could not queue the install work; running it now");
        finish_install(shopkit, shop).await;
    }
}

/// Runs install hooks, registers per-shop webhooks and creates the web pixel. Runs in the
/// [`FinishInstall`] job.
pub(crate) async fn finish_install(shopkit: &ShopKit, shop: &ShopDomain) {
    if let Err(error) = shopkit.hooks.run_installed(InstallEvent { shop: shop.clone() }).await {
        tracing::error!(%error, %shop, "an install hook failed");
    }
    register_webhooks(shopkit, shop).await;
    if let Some(settings) = &shopkit.hooks.web_pixel {
        let admin = shopkit.admin_for_installed(shop);
        if let Err(error) = shopkit_core::extensions::upsert_web_pixel(&admin, settings).await {
            tracing::error!(%error, %shop, "could not create the web pixel");
        }
    }
}

/// Subscribes the shop to the per-shop topics at the current webhook URL, moving
/// subscriptions left on an old host. Once every topic is in place, remembers the URL so
/// [`sync_webhooks_if_moved`] can tell when the app moves again. Returns whether every
/// topic is in place; failures are logged.
pub(crate) async fn register_webhooks(shopkit: &ShopKit, shop: &ShopDomain) -> bool {
    if shopkit.hooks.register_topics.is_empty() {
        return true;
    }
    let admin = shopkit.admin_for_installed(shop);
    let url = shopkit.webhook_url();
    match register_subscriptions(&admin, &shopkit.hooks.register_topics, &url).await {
        Ok(failed) if failed.is_empty() => {
            if let Err(error) = laravel::cache::put(&webhook_url_key(shop), &url, CACHE_FOREVER).await {
                tracing::warn!(%error, %shop, "could not remember the webhook URL");
            }
            true
        }
        Ok(failed) => {
            for (topic, message) in failed {
                tracing::error!(%shop, %topic, %message, "could not subscribe to a webhook topic");
            }
            false
        }
        Err(error) => {
            tracing::error!(%error, %shop, "could not register webhooks");
            false
        }
    }
}

/// Queues [`SyncWebhooks`] when the shop's per-shop webhooks were registered at another
/// URL than the current one, such as after a dev tunnel or the app's domain changed.
/// Called on embedded page loads; a cache read when nothing moved.
pub(crate) async fn sync_webhooks_if_moved(shopkit: &ShopKit, shop: &ShopDomain) {
    if shopkit.hooks.register_topics.is_empty() {
        return;
    }
    let registered: Option<String> = laravel::cache::get(&webhook_url_key(shop)).await.ok().flatten();
    if registered.as_deref() == Some(shopkit.webhook_url().as_str()) {
        return;
    }
    if let Err(error) = (SyncWebhooks { shop: shop.as_str().to_owned() }).dispatch().await {
        tracing::error!(%error, %shop, "could not queue the webhook sync");
    }
}

fn webhook_url_key(shop: &ShopDomain) -> String {
    format!("shopkit:webhook_url:{}", shop.as_str())
}

/// The cache's stand-in for "until deleted".
const CACHE_FOREVER: std::time::Duration = std::time::Duration::from_secs(10 * 365 * 86_400);
