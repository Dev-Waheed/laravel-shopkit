//! Database-backed token and receipt stores. Tokens are encrypted with the
//! application's key (`laravel::crypt`) before they are written.

use async_trait::async_trait;
use laravel::crypt;
use laravel::db::{self, col, values};
use shopkit_core::secret::Secret;
use shopkit_core::shop::ShopDomain;
use shopkit_core::tokens::{OfflineToken, OnlineToken, SaveOutcome, StoreError, TokenStore};
use shopkit_core::webhooks::{Receipt, ReceiptStore, VerifiedWebhook};

use crate::clock::unix_now;

fn store_err(error: laravel::Error) -> StoreError {
    StoreError::msg(error.to_string())
}

fn encrypt(secret: &Secret) -> Result<String, StoreError> {
    crypt::encrypt_string(secret.expose()).map_err(store_err)
}

fn decrypt(payload: &str) -> Result<Secret, StoreError> {
    crypt::decrypt_string(payload).map(Secret::new).map_err(store_err)
}

#[derive(db::FromRow)]
struct OfflineRow {
    access_token: String,
    access_expires_at: Option<i64>,
    refresh_token: Option<String>,
    refresh_expires_at: Option<i64>,
    scopes: String,
    version: i64,
}

#[derive(db::FromRow)]
struct OnlineRow {
    user_id: String,
    access_token: String,
    expires_at: i64,
    scopes: String,
}

/// Stores tokens in the `shopkit_offline_tokens` and `shopkit_online_tokens` tables.
#[derive(Debug, Default, Clone, Copy)]
pub struct DatabaseTokenStore;

#[async_trait]
impl TokenStore for DatabaseTokenStore {
    async fn offline(&self, shop: &ShopDomain) -> Result<Option<OfflineToken>, StoreError> {
        let row: Option<OfflineRow> = db::table("shopkit_offline_tokens")
            .filter(col("shop_domain").eq(shop.as_str()))
            .use_write_connection()
            .first()
            .await
            .map_err(store_err)?;
        let Some(row) = row else { return Ok(None) };
        Ok(Some(OfflineToken {
            access_token: decrypt(&row.access_token)?,
            access_expires_at: row.access_expires_at,
            refresh_token: row.refresh_token.as_deref().map(decrypt).transpose()?,
            refresh_expires_at: row.refresh_expires_at,
            scopes: row.scopes,
            version: row.version,
        }))
    }

    async fn save_offline(
        &self,
        shop: &ShopDomain,
        token: &OfflineToken,
        expected_version: Option<i64>,
    ) -> Result<SaveOutcome, StoreError> {
        let access = encrypt(&token.access_token)?;
        let refresh = token.refresh_token.as_ref().map(encrypt).transpose()?;
        let now = laravel::now().timestamp();

        if let Some(expected) = expected_version {
            let updated = db::table("shopkit_offline_tokens")
                .filter(col("shop_domain").eq(shop.as_str()) & col("version").eq(expected))
                .update(values! {
                    access_token: access,
                    access_expires_at: token.access_expires_at,
                    refresh_token: refresh,
                    refresh_expires_at: token.refresh_expires_at,
                    scopes: token.scopes.as_str(),
                    version: expected + 1,
                    updated_at: now,
                })
                .await
                .map_err(store_err)?;
            return Ok(if updated == 1 { SaveOutcome::Saved(expected + 1) } else { SaveOutcome::Conflict });
        }

        let current: Option<i64> = db::table("shopkit_offline_tokens")
            .filter(col("shop_domain").eq(shop.as_str()))
            .use_write_connection()
            .value("version")
            .await
            .map_err(store_err)?;
        let version = current.unwrap_or(0) + 1;
        db::table("shopkit_offline_tokens")
            .upsert(
                values! {
                    shop_domain: shop.as_str(),
                    access_token: access,
                    access_expires_at: token.access_expires_at,
                    refresh_token: refresh,
                    refresh_expires_at: token.refresh_expires_at,
                    scopes: token.scopes.as_str(),
                    version: version,
                    created_at: now,
                    updated_at: now,
                },
                ["shop_domain"],
                [
                    "access_token",
                    "access_expires_at",
                    "refresh_token",
                    "refresh_expires_at",
                    "scopes",
                    "version",
                    "updated_at",
                ],
            )
            .await
            .map_err(store_err)?;
        Ok(SaveOutcome::Saved(version))
    }

    async fn online(&self, shop: &ShopDomain, user_id: &str) -> Result<Option<OnlineToken>, StoreError> {
        let row: Option<OnlineRow> = db::table("shopkit_online_tokens")
            .filter(col("shop_domain").eq(shop.as_str()) & col("user_id").eq(user_id))
            .first()
            .await
            .map_err(store_err)?;
        let Some(row) = row else { return Ok(None) };
        Ok(Some(OnlineToken {
            access_token: decrypt(&row.access_token)?,
            expires_at: row.expires_at,
            user_id: row.user_id,
            scopes: row.scopes,
        }))
    }

    async fn save_online(&self, shop: &ShopDomain, token: &OnlineToken) -> Result<(), StoreError> {
        let now = laravel::now().timestamp();
        db::table("shopkit_online_tokens")
            .upsert(
                values! {
                    shop_domain: shop.as_str(),
                    user_id: token.user_id.as_str(),
                    access_token: encrypt(&token.access_token)?,
                    expires_at: token.expires_at,
                    scopes: token.scopes.as_str(),
                    created_at: now,
                    updated_at: now,
                },
                ["shop_domain", "user_id"],
                ["access_token", "expires_at", "scopes", "updated_at"],
            )
            .await
            .map_err(store_err)?;
        Ok(())
    }

    async fn forget_shop(&self, shop: &ShopDomain) -> Result<(), StoreError> {
        db::table("shopkit_offline_tokens")
            .filter(col("shop_domain").eq(shop.as_str()))
            .delete()
            .await
            .map_err(store_err)?;
        db::table("shopkit_online_tokens")
            .filter(col("shop_domain").eq(shop.as_str()))
            .delete()
            .await
            .map_err(store_err)?;
        db::table("shopkit_legacy_token_backups")
            .filter(col("shop_domain").eq(shop.as_str()))
            .delete()
            .await
            .map_err(store_err)?;
        Ok(())
    }

    async fn backup_legacy(&self, shop: &ShopDomain, legacy_token: &Secret) -> Result<(), StoreError> {
        let now = unix_now();
        // Copies past Shopify's retry window are useless secrets; drop them.
        db::table("shopkit_legacy_token_backups")
            .filter(col("backed_up_at").lt(now - LEGACY_RETRY_WINDOW_SECS))
            .delete()
            .await
            .map_err(store_err)?;
        let access = encrypt(legacy_token)?;
        let inserted = db::table("shopkit_legacy_token_backups")
            .insert_or_ignore(values! { shop_domain: shop.as_str(), access_token: access.clone(), backed_up_at: now })
            .await
            .map_err(store_err)?;
        if inserted == 0 {
            db::table("shopkit_legacy_token_backups")
                .filter(col("shop_domain").eq(shop.as_str()))
                .update(values! { access_token: access, backed_up_at: now })
                .await
                .map_err(store_err)?;
        }
        Ok(())
    }

    async fn legacy_backup(&self, shop: &ShopDomain) -> Result<Option<Secret>, StoreError> {
        let access: Option<String> = db::table("shopkit_legacy_token_backups")
            .filter(
                col("shop_domain").eq(shop.as_str()) & col("backed_up_at").ge(unix_now() - LEGACY_RETRY_WINDOW_SECS),
            )
            .use_write_connection()
            .value("access_token")
            .await
            .map_err(store_err)?;
        access.as_deref().map(decrypt).transpose()
    }
}

/// How long Shopify replays a legacy-token migration for a retry: seven days.
const LEGACY_RETRY_WINDOW_SECS: i64 = 7 * 86_400;

/// Records webhook IDs in `shopkit_webhook_receipts`, relying on its unique index.
#[derive(Debug, Default, Clone, Copy)]
pub struct DatabaseReceiptStore;

#[async_trait]
impl ReceiptStore for DatabaseReceiptStore {
    async fn record(&self, webhook: &VerifiedWebhook) -> Result<Receipt, StoreError> {
        let inserted = db::table("shopkit_webhook_receipts")
            .insert_or_ignore(values! {
                webhook_id: webhook.webhook_id.as_str(),
                event_id: webhook.event_id.as_deref(),
                topic: webhook.topic.as_str(),
                shop_domain: webhook.shop.as_str(),
                status: "received",
                received_at: unix_now(),
            })
            .await
            .map_err(store_err)?;
        if inserted == 1 {
            return Ok(Receipt::New);
        }
        // A delivery we answered with an error is Shopify's to retry: take it back once.
        let reclaimed = db::table("shopkit_webhook_receipts")
            .filter(col("webhook_id").eq(webhook.webhook_id.as_str()) & col("status").eq("failed"))
            .update(values! { status: "received", received_at: unix_now() })
            .await
            .map_err(store_err)?;
        Ok(if reclaimed == 1 { Receipt::New } else { Receipt::Duplicate })
    }
}

/// Marks a receipt as processed or failed.
pub(crate) async fn mark_receipt(webhook_id: &str, status: &str) -> laravel::Result<()> {
    db::table("shopkit_webhook_receipts")
        .filter(col("webhook_id").eq(webhook_id))
        .update(values! { status: status, processed_at: unix_now() })
        .await?;
    Ok(())
}

/// Sets a shop's status and returns whether this call changed it.
///
/// `uninstalled` and `redacted` only count once: when two deliveries of the same event
/// race (Shopify can send `app/uninstalled` more than once, with different webhook IDs),
/// the database lets exactly one of them make the change, so uninstall hooks run once.
/// `installed` always counts, since a reinstall is a new install.
pub(crate) async fn set_shop_status(shop: &ShopDomain, status: &str) -> laravel::Result<bool> {
    let now = unix_now();
    let laravel_now = laravel::now().timestamp();
    db::table("shopkit_shops")
        .insert_or_ignore(values! {
            domain: shop.as_str(),
            status: "new",
            created_at: laravel_now,
            updated_at: laravel_now,
        })
        .await?;
    let this_shop = col("domain").eq(shop.as_str());
    let changed =
        match status {
            "installed" => db::table("shopkit_shops")
                .filter(this_shop)
                .update(
                    values! { status: status, installed_at: now, uninstalled_at: None::<i64>, updated_at: laravel_now },
                )
                .await?,
            "uninstalled" => {
                db::table("shopkit_shops")
                    .filter(this_shop & col("status").ne(status) & col("status").ne("redacted"))
                    .update(values! { status: status, uninstalled_at: now, updated_at: laravel_now })
                    .await?
            }
            _ => {
                db::table("shopkit_shops")
                    .filter(this_shop & col("status").ne(status))
                    .update(values! { status: status, redacted_at: now, updated_at: laravel_now })
                    .await?
            }
        };
    Ok(changed > 0)
}

#[cfg(feature = "legacy-billing")]
/// Notes when the shop's first free trial began (legacy billing). Kept across
/// uninstalls, so reinstalling does not start a new trial.
pub(crate) async fn start_trial(shop: &ShopDomain, trial_days: i64) {
    if trial_days <= 0 {
        return;
    }
    let result = db::table("shopkit_shops")
        .filter(col("domain").eq(shop.as_str()) & col("trial_started_at").is_null())
        .update(values! { trial_started_at: unix_now() })
        .await;
    if let Err(error) = result {
        tracing::warn!(%error, %shop, "could not record the trial start");
    }
}

#[cfg(feature = "legacy-billing")]
/// Trial days left for `shop` on a plan offering `plan_days`. The day a trial started
/// counts as used, so installing and uninstalling on the same day still uses it up.
pub(crate) async fn remaining_trial_days(shop: &ShopDomain, plan_days: u32) -> u32 {
    if plan_days == 0 {
        return 0;
    }
    let started: Option<Option<i64>> = match db::table("shopkit_shops")
        .filter(col("domain").eq(shop.as_str()))
        .use_write_connection()
        .value("trial_started_at")
        .await
    {
        Ok(value) => value,
        Err(error) => {
            tracing::warn!(%error, %shop, "could not read the trial start; offering the full trial");
            return plan_days;
        }
    };
    let Some(started) = started.flatten() else { return plan_days };
    let used = (unix_now() - started).max(0) / 86_400 + 1;
    u32::try_from(i64::from(plan_days) - used).unwrap_or(0)
}

/// When the shop was last installed (unix seconds), if ShopKit has seen it.
pub(crate) async fn installed_at(shop: &ShopDomain) -> laravel::Result<Option<i64>> {
    let value: Option<Option<i64>> = db::table("shopkit_shops")
        .filter(col("domain").eq(shop.as_str()))
        .use_write_connection()
        .value("installed_at")
        .await?;
    Ok(value.flatten())
}

/// Records a subscription or one-time charge, from a billing return or the
/// `app_subscriptions/update` webhook.
pub(crate) async fn upsert_charge(
    shop: &ShopDomain,
    charge_id: &str,
    kind: &str,
    name: &str,
    status: &str,
    test: bool,
) -> laravel::Result<()> {
    db::table("shopkit_subscriptions")
        .upsert(
            values! {
                shop_domain: shop.as_str(),
                charge_id: charge_id,
                kind: kind,
                name: name,
                status: status,
                test: test,
                synced_at: unix_now(),
            },
            ["charge_id"],
            ["name", "status", "test", "synced_at"],
        )
        .await?;
    Ok(())
}

/// Updates the stored scopes after `app/scopes_update`.
pub(crate) async fn update_scopes(shop: &ShopDomain, scopes: &str) -> laravel::Result<()> {
    db::table("shopkit_offline_tokens")
        .filter(col("shop_domain").eq(shop.as_str()))
        .update(values! { scopes: scopes })
        .await?;
    Ok(())
}
