//! Console commands.

use laravel::console::{Console, command};
use laravel::container::Inject;
use laravel::db::{self, col};
use shopkit_core::shop::ShopDomain;
use shopkit_core::webhooks::toml_snippet;

use crate::jobs::{MigrateShopToken, RenewShopToken};
use crate::service::ShopKit;

/// Check ShopKit's settings and print what to put in shopify.app.toml.
#[command("shopkit:doctor")]
pub async fn doctor(console: &mut Console, shopkit: Inject<ShopKit>) -> laravel::Result<u8> {
    let config = shopkit.app_config();
    let mut problems = config.problems();
    if shopkit.settings().app_handle.is_empty() {
        problems.push("SHOPIFY_APP_HANDLE is empty, so plan checks cannot link to the plan page".to_owned());
    }
    if !shopkit.settings().shop_base_override.is_empty() {
        problems.push("SHOPKIT_SHOP_BASE_OVERRIDE is set; use it only in tests".to_owned());
    }

    console.line(format!("App URL:      {}", config.app_url));
    console.line(format!("API version:  {}", config.api_version));
    console.line(format!("Webhook URL:  {}", shopkit.webhook_url()));
    console.line(format!("Bounce page:  {}", crate::routes::bounce_path(&shopkit.settings().route_prefix)));
    let base = config.app_url.as_str().trim_end_matches('/');
    console.line(format!(
        "OAuth callback (redirect_urls): {base}/api{}",
        crate::auth::callback_path(&shopkit.settings().route_prefix)
    ));
    if let Some(shop) = shopkit.single_store() {
        console.line(format!("Custom app store: {shop}"));
    } else if !shopkit.settings().shop_domain.is_empty() {
        problems.push("SHOPIFY_SHOP_DOMAIN is set but invalid, or SHOPIFY_ACCESS_TOKEN is missing".to_owned());
    }
    console.line("");
    console.line("Add this to shopify.app.toml:");
    console.line(toml_snippet(&config.api_version, &shopkit.webhook_url()));
    console.line("Then run `shopify app deploy` and `shopify app security check`.");

    if problems.is_empty() {
        console.info("ShopKit looks good.");
        Ok(0)
    } else {
        for problem in &problems {
            console.error(problem.clone());
        }
        Ok(1)
    }
}

/// Move shops with legacy non-expiring offline tokens to expiring tokens. One-way:
/// Shopify revokes each legacy token it exchanges. ShopKit keeps a copy for seven days
/// so `shopkit:recover-token` can restore a shop whose new token was lost.
#[command("shopkit:migrate-tokens")]
pub async fn migrate_tokens(
    /// Only list the shops that would be migrated.
    #[arg(long)]
    dry_run: bool,
    /// Only this shop.
    #[arg(long)]
    shop: Option<String>,
    /// Queue one job per shop instead of migrating now.
    #[arg(long)]
    queue: bool,
    console: &mut Console,
    shopkit: Inject<ShopKit>,
) -> laravel::Result<u8> {
    let mut query = db::table("shopkit_offline_tokens").filter(col("access_expires_at").is_null());
    if let Some(shop) = &shop {
        let shop = ShopDomain::parse(shop).map_err(|e| laravel::abort_with(422, e.to_string()))?;
        query = query.filter(col("shop_domain").eq(shop.as_str()));
    }
    let shops: Vec<String> = query.pluck("shop_domain").await?;
    if shops.is_empty() {
        console.info("Every shop already has an expiring token.");
        return Ok(0);
    }
    let mut failures = 0;
    for domain in shops {
        let Ok(shop) = ShopDomain::parse(&domain) else { continue };
        if dry_run {
            console.line(format!("would migrate {shop}"));
        } else if queue {
            MigrateShopToken { shop: shop.to_string() }.dispatch().await?;
            console.line(format!("queued {shop}"));
        } else {
            match shopkit.tokens().migrate_legacy(&shop).await {
                Ok(true) => console.line(format!("migrated {shop}")),
                Ok(false) => console.line(format!("skipped {shop}")),
                Err(error) => {
                    failures += 1;
                    console.error(format!("{shop}: {error}"));
                }
            }
        }
    }
    Ok(u8::from(failures > 0))
}

/// Recover a shop whose migrated token was lost, from the legacy token ShopKit kept
/// before migrating. Works for seven days after the migration; for later losses the
/// merchant must open the app again. Only run it for a shop whose token is broken.
#[command("shopkit:recover-token")]
pub async fn recover_token(
    /// The shop, such as cool-store.myshopify.com.
    shop: String,
    console: &mut Console,
    shopkit: Inject<ShopKit>,
) -> laravel::Result<u8> {
    let shop = ShopDomain::parse(&shop).map_err(|e| laravel::abort_with(422, e.to_string()))?;
    match shopkit.tokens().recover_migration(&shop).await {
        Ok(true) => {
            console.info(format!("recovered {shop}"));
            Ok(0)
        }
        Ok(false) => {
            console.error(format!(
                "{shop}: no legacy token from the last seven days; the merchant has to open the app to reconnect"
            ));
            Ok(1)
        }
        Err(error) => {
            console.error(format!("{shop}: {error}"));
            Ok(1)
        }
    }
}

/// Renew expiring tokens whose refresh token runs out soon, so shops that have not
/// opened the app for weeks keep working. Schedule it daily.
#[command("shopkit:refresh-tokens")]
pub async fn refresh_tokens(
    /// Renew refresh tokens that expire within this many days (default: SHOPKIT_RENEWAL_DAYS).
    #[arg(long)]
    days: Option<i64>,
    /// Only list the shops that would be renewed.
    #[arg(long)]
    dry_run: bool,
    /// Only this shop.
    #[arg(long)]
    shop: Option<String>,
    /// Queue one job per shop instead of renewing now.
    #[arg(long)]
    queue: bool,
    console: &mut Console,
    shopkit: Inject<ShopKit>,
) -> laravel::Result<u8> {
    let days = days.unwrap_or(shopkit.settings().renewal_days).max(1);
    let cutoff = crate::clock::unix_now() + days * 86_400;
    let mut query = db::table("shopkit_offline_tokens")
        .filter(col("refresh_expires_at").is_not_null() & col("refresh_expires_at").le(cutoff));
    if let Some(shop) = &shop {
        let shop = ShopDomain::parse(shop).map_err(|e| laravel::abort_with(422, e.to_string()))?;
        query = query.filter(col("shop_domain").eq(shop.as_str()));
    }
    let shops: Vec<String> = query.pluck("shop_domain").await?;
    if shops.is_empty() {
        console.info(format!("No refresh tokens expire within {days} days."));
        return Ok(0);
    }
    let mut failures = 0;
    for domain in shops {
        let Ok(shop) = ShopDomain::parse(&domain) else { continue };
        if dry_run {
            console.line(format!("would renew {shop}"));
        } else if queue {
            RenewShopToken { shop: shop.to_string(), days }.dispatch().await?;
            console.line(format!("queued {shop}"));
        } else {
            match shopkit.tokens().renew_if_dormant(&shop, days * 86_400).await {
                Ok(true) => console.line(format!("renewed {shop}")),
                Ok(false) => console.line(format!("skipped {shop}")),
                Err(error) => {
                    failures += 1;
                    console.error(format!("{shop}: {error}"));
                }
            }
        }
    }
    Ok(u8::from(failures > 0))
}
