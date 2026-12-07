//! Queries over installed shops and their charges, for jobs, commands and dashboards.

use laravel::db::{self, col, values};
use serde::Serialize;
use shopkit_core::shop::ShopDomain;

/// A charge ShopKit has seen, from a billing return or `app_subscriptions/update`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, db::FromRow)]
pub struct StoredCharge {
    /// The charge's global ID.
    pub charge_id: String,
    /// `recurring` or `one_time`.
    pub kind: String,
    /// Plan or charge name.
    pub name: String,
    /// Status as Shopify last reported it, such as `ACTIVE` or `CANCELLED`.
    pub status: String,
    /// Whether it is a test charge.
    pub test: bool,
    /// When ShopKit last updated it, in Unix seconds.
    pub synced_at: i64,
}

/// Every shop that currently has the app installed.
pub async fn installed() -> laravel::Result<Vec<ShopDomain>> {
    let domains: Vec<String> = db::table("shopkit_shops").filter(col("status").eq("installed")).pluck("domain").await?;
    Ok(domains.iter().filter_map(|d| ShopDomain::parse(d).ok()).collect())
}

/// A shop's status: `installed`, `uninstalled` or `redacted`, or `None` if never seen.
pub async fn status(shop: &ShopDomain) -> laravel::Result<Option<String>> {
    db::table("shopkit_shops").filter(col("domain").eq(shop.as_str())).value("status").await
}

/// The charges recorded for a shop, newest first.
pub async fn charges(shop: &ShopDomain) -> laravel::Result<Vec<StoredCharge>> {
    db::table("shopkit_subscriptions")
        .select(["charge_id", "kind", "name", "status", "test", "synced_at"])
        .filter(col("shop_domain").eq(shop.as_str()))
        .order_by(col("synced_at").desc())
        .get()
        .await
}

/// The shop's active recurring plan name from the recorded charges, if any. For access
/// checks prefer `billing::require_plan`, which asks Shopify.
pub async fn active_plan(shop: &ShopDomain) -> laravel::Result<Option<String>> {
    Ok(charges(shop).await?.into_iter().find(|c| c.kind == "recurring" && c.status == "ACTIVE").map(|c| c.name))
}

/// Records a shop as installed, for imports from another system. Normal installs are
/// recorded automatically.
pub async fn mark_installed(shop: &ShopDomain) -> laravel::Result<()> {
    crate::store::set_shop_status(shop, "installed").await.map(|_| ())
}

/// Gives a shop a fresh free trial on its next subscription (legacy billing). Normally a
/// shop gets one trial, however often it reinstalls.
pub async fn reset_trial(shop: &ShopDomain) -> laravel::Result<()> {
    db::table("shopkit_shops")
        .filter(col("domain").eq(shop.as_str()))
        .update(values! { trial_started_at: None::<i64> })
        .await?;
    Ok(())
}

/// When the shop's free trial began (unix seconds), if it has had one.
pub async fn trial_started_at(shop: &ShopDomain) -> laravel::Result<Option<i64>> {
    let value: Option<Option<i64>> =
        db::table("shopkit_shops").filter(col("domain").eq(shop.as_str())).value("trial_started_at").await?;
    Ok(value.flatten())
}

/// Lets a shop use the app without a plan (or takes that away). Grandfathered shops pass
/// `Subscribed` and `require_plan`, for example early customers or partners.
pub async fn set_grandfathered(shop: &ShopDomain, grandfathered: bool) -> laravel::Result<()> {
    db::table("shopkit_shops")
        .filter(col("domain").eq(shop.as_str()))
        .update(laravel::db::values! { grandfathered: grandfathered })
        .await?;
    Ok(())
}

/// Whether a shop is grandfathered.
pub async fn is_grandfathered(shop: &ShopDomain) -> laravel::Result<bool> {
    let value: Option<bool> =
        db::table("shopkit_shops").filter(col("domain").eq(shop.as_str())).value("grandfathered").await?;
    Ok(value.unwrap_or(false))
}
