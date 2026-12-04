//! What happens when a shop gets its first token.

use shopkit_core::shop::ShopDomain;
use shopkit_core::webhooks::{register_script_tags, register_subscriptions};

use crate::service::{InstallEvent, ShopKit};
use crate::store::set_shop_status;

/// Records the install, runs install hooks and registers per-shop webhooks. Failures are
/// logged, not returned: the merchant has already approved the install.
pub(crate) async fn after_install(shopkit: &ShopKit, shop: &ShopDomain) {
    if let Err(error) = set_shop_status(shop, "installed").await {
        tracing::error!(%error, %shop, "could not record the install");
    }
    if let Err(error) = shopkit.hooks.run_installed(InstallEvent { shop: shop.clone() }).await {
        tracing::error!(%error, %shop, "an install hook failed");
    }
    if !shopkit.hooks.register_topics.is_empty() {
        let admin = shopkit.admin_for_installed(shop);
        match register_subscriptions(&admin, &shopkit.hooks.register_topics, &shopkit.webhook_url()).await {
            Ok(failed) => {
                for (topic, message) in failed {
                    tracing::error!(%shop, %topic, %message, "could not subscribe to a webhook topic");
                }
            }
            Err(error) => tracing::error!(%error, %shop, "could not register webhooks"),
        }
    }
    if !shopkit.hooks.script_tags.is_empty() {
        let admin = shopkit.admin_for_installed(shop);
        match register_script_tags(&admin, &shopkit.hooks.script_tags).await {
            Ok(failed) => {
                for (src, message) in failed {
                    tracing::error!(%shop, %src, %message, "could not add a script tag");
                }
            }
            Err(error) => tracing::error!(%error, %shop, "could not add script tags"),
        }
    }
    if let Some(settings) = &shopkit.hooks.web_pixel {
        let admin = shopkit.admin_for_installed(shop);
        if let Err(error) = shopkit_core::extensions::upsert_web_pixel(&admin, settings).await {
            tracing::error!(%error, %shop, "could not create the web pixel");
        }
    }
}
