//! Keeps every shop's offline token fresh, with at most one refresh per shop at a time.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crate::clock::SharedClock;
use crate::config::AppConfig;
use crate::oauth::{ExchangeError, TokenClient};
use crate::session_token::SessionClaims;
use crate::shop::ShopDomain;
use crate::tokens::{OfflineToken, OnlineToken, SaveOutcome, StoreError, TokenStore};

/// Why a usable token could not be produced.
#[derive(Debug, thiserror::Error)]
pub enum TokenError {
    /// The app has no token for this shop. It is not installed, or was uninstalled.
    #[error("the app is not installed on {0}")]
    NotInstalled(ShopDomain),
    /// The refresh token expired or was rejected. A fresh token exchange from the
    /// embedded app (with a new session token) will install a new token.
    #[error("the refresh token for {0} can no longer be used; open the app in the Shopify admin to re-authorize")]
    ReauthorizationRequired(ShopDomain),
    /// An application-only token was asked for, but no app key is configured. A server
    /// setting, not something the merchant can fix.
    #[error(
        "application-only tokens need an app key: run `shopkit:app-key`, then set SHOPIFY_APP_KEY_ID and SHOPIFY_APP_PRIVATE_KEY (or SHOPIFY_APP_PRIVATE_KEY_PATH)"
    )]
    AppKeyMissing,
    /// The token endpoint failed.
    #[error(transparent)]
    Exchange(#[from] ExchangeError),
    /// The store failed.
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// The result of making sure a shop has an offline token.
#[derive(Debug, Clone)]
pub struct Installed {
    /// A token that is valid now.
    pub token: OfflineToken,
    /// True when this call created the shop's first token (a fresh install or reinstall).
    pub newly_installed: bool,
}

/// Hands out fresh tokens.
///
/// Within one process, a per-shop async lock means only one refresh runs at a time.
/// Across processes, saves are compare-and-swap on the token's version, so when two
/// servers refresh at once, one save wins and the other server re-reads the winner.
#[derive(Debug, Clone)]
pub struct TokenManager {
    config: Arc<AppConfig>,
    store: Arc<dyn TokenStore>,
    client: TokenClient,
    clock: SharedClock,
    locks: Arc<Mutex<HashMap<ShopDomain, Arc<tokio::sync::Mutex<()>>>>>,
    app_only: Arc<Mutex<HashMap<ShopDomain, AppOnlyEntry>>>,
}

/// The `version` of a token from [`TokenManager::app_only_token`]. Such tokens are never
/// stored; the version tells [`TokenManager::refresh`] which kind of token got a `401`.
pub const APP_ONLY_VERSION: i64 = -1;

/// When Shopify refuses a refresh token, how often and how long to re-read the store
/// for a new token saved by another server that used the same refresh token first.
const RIVAL_SAVE_POLLS: u32 = 20;
const RIVAL_SAVE_INTERVAL: std::time::Duration = std::time::Duration::from_millis(50);

#[derive(Debug, Clone)]
struct AppOnlyEntry {
    token: OfflineToken,
    /// Renew after this time (a random 3 to 8 minutes before expiry, so servers spread out).
    renew_at: i64,
    /// The stored token's version when this shop fell back. A new stored token (the
    /// merchant reopened the app) ends the fallback.
    fallback_from: Option<i64>,
}

impl TokenManager {
    /// A manager over this store.
    pub fn new(config: Arc<AppConfig>, store: Arc<dyn TokenStore>, client: TokenClient, clock: SharedClock) -> Self {
        Self { config, store, client, clock, locks: Arc::default(), app_only: Arc::default() }
    }

    /// The app settings.
    pub fn config(&self) -> &AppConfig {
        &self.config
    }

    /// The token store.
    pub fn store(&self) -> &Arc<dyn TokenStore> {
        &self.store
    }

    /// The clock.
    pub fn now(&self) -> i64 {
        self.clock.now()
    }

    fn lock_for(&self, shop: &ShopDomain) -> Arc<tokio::sync::Mutex<()>> {
        let mut locks = self.locks.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        locks.entry(shop.clone()).or_default().clone()
    }

    /// Makes sure the shop from a verified session token has a usable offline token,
    /// running a token exchange when it has none (first load after install) or when its
    /// refresh token can no longer be used.
    ///
    /// `session_token` must be the raw token that produced `claims`.
    pub async fn ensure_installed(&self, claims: &SessionClaims, session_token: &str) -> Result<Installed, TokenError> {
        let shop = &claims.shop;
        match self.fresh_offline(shop).await {
            // A legacy non-expiring token is upgraded by the exchange below, and a shop on
            // application-only tokens gets a real offline token again.
            Ok(token) if token.is_expiring() && token.version != APP_ONLY_VERSION => {
                return Ok(Installed { token, newly_installed: false });
            }
            Ok(_) => {}
            Err(TokenError::NotInstalled(_) | TokenError::ReauthorizationRequired(_) | TokenError::AppKeyMissing) => {}
            Err(other) => return Err(other),
        }

        let lock = self.lock_for(shop);
        let _guard = lock.lock().await;
        // Another request may have finished the exchange while we waited.
        let existing = self.store.offline(shop).await?;
        if let Some(token) = &existing
            && token.is_expiring()
            && !token.needs_refresh(self.now(), self.config.refresh_skew_secs)
            && !self.is_app_only(shop)
        {
            return Ok(Installed { token: token.clone(), newly_installed: false });
        }
        let token = self.client.exchange_offline(&self.config, shop, session_token, self.now()).await?;
        let version = match self.store.save_offline(shop, &token, None).await? {
            SaveOutcome::Saved(version) => version,
            SaveOutcome::Conflict => return Err(StoreError::msg("unconditional save reported a conflict").into()),
        };
        self.end_fallback(shop);
        Ok(Installed { token: OfflineToken { version, ..token }, newly_installed: existing.is_none() })
    }

    /// Finishes an authorization code grant install. The caller must already have checked
    /// the redirect's `hmac`, `timestamp` and `state`. Always stores an expiring token.
    pub async fn install_with_code(&self, shop: &ShopDomain, code: &str) -> Result<Installed, TokenError> {
        let lock = self.lock_for(shop);
        let _guard = lock.lock().await;
        let existing = self.store.offline(shop).await?;
        let token = self.client.authorization_code(&self.config, shop, code, self.now()).await?;
        let version = match self.store.save_offline(shop, &token, None).await? {
            SaveOutcome::Saved(version) => version,
            SaveOutcome::Conflict => return Err(StoreError::msg("unconditional save reported a conflict").into()),
        };
        Ok(Installed { token: OfflineToken { version, ..token }, newly_installed: existing.is_none() })
    }

    /// The shop's offline token, refreshed first if it expires soon.
    ///
    /// With an app key configured, a shop whose stored token can no longer be used gets
    /// an application-only token instead of [`TokenError::ReauthorizationRequired`].
    pub async fn fresh_offline(&self, shop: &ShopDomain) -> Result<OfflineToken, TokenError> {
        let token = self.store.offline(shop).await?.ok_or_else(|| TokenError::NotInstalled(shop.clone()))?;
        if self.store.is_pinned(shop) {
            return Ok(token);
        }
        if let Some(from) = self.fallback_from(shop) {
            if from == Some(token.version) {
                return self.app_only_token(shop).await;
            }
            // A new token was stored since the fallback, so the shop is back to normal.
            self.end_fallback(shop);
        }
        if !token.is_expiring() && self.config.auto_migrate_legacy {
            match self.migrate_legacy(shop).await {
                Ok(true) => {
                    return self.store.offline(shop).await?.ok_or_else(|| TokenError::NotInstalled(shop.clone()));
                }
                Ok(false) => {}
                Err(error) => tracing::warn!(%error, %shop, "automatic token migration failed; using the legacy token"),
            }
            return Ok(token);
        }
        if !token.needs_refresh(self.now(), self.config.refresh_skew_secs) {
            return Ok(token);
        }
        self.refresh(shop, Some(token.version)).await
    }

    /// Refreshes the shop's token now if its refresh token expires within `within_secs`,
    /// so shops that have not used the app for a while do not lose access. Returns
    /// whether it refreshed. Pinned and legacy tokens are skipped.
    pub async fn renew_if_dormant(&self, shop: &ShopDomain, within_secs: i64) -> Result<bool, TokenError> {
        if self.store.is_pinned(shop) {
            return Ok(false);
        }
        let token = self.store.offline(shop).await?.ok_or_else(|| TokenError::NotInstalled(shop.clone()))?;
        let due = token.is_expiring()
            && token.refresh_expires_at.is_some_and(|at| at - within_secs <= self.now())
            && token.can_refresh(self.now());
        if !due {
            return Ok(false);
        }
        let lock = self.lock_for(shop);
        let _guard = lock.lock().await;
        let current = self.store.offline(shop).await?.ok_or_else(|| TokenError::NotInstalled(shop.clone()))?;
        if current.version != token.version {
            return Ok(false);
        }
        let Some(refresh_token) = &current.refresh_token else { return Ok(false) };
        let fresh = self.client.refresh(&self.config, shop, refresh_token, self.now()).await?;
        Ok(matches!(self.store.save_offline(shop, &fresh, Some(current.version)).await?, SaveOutcome::Saved(_)))
    }

    /// Refreshes the shop's token unless someone else already moved it past `seen_version`.
    /// Used after Shopify answers 401 to a request made with version `seen_version`.
    pub async fn refresh(&self, shop: &ShopDomain, seen_version: Option<i64>) -> Result<OfflineToken, TokenError> {
        let lock = self.lock_for(shop);
        let _guard = lock.lock().await;

        let current = self.store.offline(shop).await?.ok_or_else(|| TokenError::NotInstalled(shop.clone()))?;
        if seen_version == Some(APP_ONLY_VERSION) {
            // Shopify refused an application-only token: get another one.
            self.end_fallback(shop);
            return self.fall_back(shop, current.version, TokenError::ReauthorizationRequired(shop.clone())).await;
        }
        let now = self.now();
        let already_refreshed = seen_version.is_some_and(|seen| current.version != seen);
        if already_refreshed && !current.needs_refresh(now, self.config.refresh_skew_secs) {
            return Ok(current);
        }
        if self.store.is_pinned(shop) {
            return Ok(current);
        }
        if !current.is_expiring() {
            // A legacy token cannot be refreshed. After a 401 it has been revoked (for
            // example by a migration whose result was lost).
            if seen_version.is_some() && self.config.app_key.is_some() {
                return self.fall_back(shop, current.version, TokenError::ReauthorizationRequired(shop.clone())).await;
            }
            return Ok(current);
        }
        if !current.can_refresh(now) {
            return self.fall_back(shop, current.version, TokenError::ReauthorizationRequired(shop.clone())).await;
        }
        let Some(refresh_token) = &current.refresh_token else {
            return self.fall_back(shop, current.version, TokenError::ReauthorizationRequired(shop.clone())).await;
        };

        let fresh = match self.client.refresh(&self.config, shop, refresh_token, now).await {
            Ok(fresh) => fresh,
            Err(ExchangeError::InvalidRefreshToken) => {
                // Another server may have used this refresh token a moment ago and not
                // saved its new token yet: give it a short while before giving up.
                for attempt in 0..=RIVAL_SAVE_POLLS {
                    if let Some(latest) = self.store.offline(shop).await?
                        && latest.version != current.version
                    {
                        return Ok(latest);
                    }
                    if attempt < RIVAL_SAVE_POLLS {
                        tokio::time::sleep(RIVAL_SAVE_INTERVAL).await;
                    }
                }
                return self.fall_back(shop, current.version, TokenError::ReauthorizationRequired(shop.clone())).await;
            }
            Err(other) => return Err(other.into()),
        };
        match self.store.save_offline(shop, &fresh, Some(current.version)).await? {
            SaveOutcome::Saved(version) => Ok(OfflineToken { version, ..fresh }),
            SaveOutcome::Conflict => {
                self.store.offline(shop).await?.ok_or_else(|| TokenError::NotInstalled(shop.clone()))
            }
        }
    }

    /// Moves a shop from a legacy non-expiring token to an expiring one. Does nothing
    /// for shops that already have an expiring token. Returns whether it migrated.
    pub async fn migrate_legacy(&self, shop: &ShopDomain) -> Result<bool, TokenError> {
        if self.store.is_pinned(shop) {
            return Ok(false);
        }
        let lock = self.lock_for(shop);
        let _guard = lock.lock().await;
        let current = self.store.offline(shop).await?.ok_or_else(|| TokenError::NotInstalled(shop.clone()))?;
        if current.is_expiring() {
            return Ok(false);
        }
        // Shopify revokes the legacy token on this exchange; keep a copy first so a lost
        // result can be recovered (see `recover_migration`).
        self.store.backup_legacy(shop, &current.access_token).await?;
        let fresh = self.client.migrate_legacy(&self.config, shop, &current.access_token, self.now()).await?;
        match self.store.save_offline(shop, &fresh, Some(current.version)).await? {
            SaveOutcome::Saved(_) => Ok(true),
            SaveOutcome::Conflict => {
                // Another process changed the token while we exchanged. If it did not
                // end up expiring, ours is the only good copy, so keep it.
                let latest = self.store.offline(shop).await?;
                if latest.as_ref().is_some_and(OfflineToken::is_expiring) {
                    Ok(false)
                } else {
                    self.store.save_offline(shop, &fresh, None).await?;
                    Ok(true)
                }
            }
        }
    }

    /// Re-runs a lost legacy migration from the copy kept by the token store.
    ///
    /// For seven days Shopify answers a retry with the original legacy token with the
    /// same token pair it issued the first time. Use this for a shop whose migrated token
    /// was lost (a failed write, a database restored from before the migration): it
    /// saves that pair again. Do not run it for shops that work, since their pair may
    /// have been refreshed since. Returns `false` when there is no usable copy.
    pub async fn recover_migration(&self, shop: &ShopDomain) -> Result<bool, TokenError> {
        if self.store.is_pinned(shop) {
            return Ok(false);
        }
        let lock = self.lock_for(shop);
        let _guard = lock.lock().await;
        let Some(legacy) = self.store.legacy_backup(shop).await? else { return Ok(false) };
        let fresh = self.client.migrate_legacy(&self.config, shop, &legacy, self.now()).await?;
        self.store.save_offline(shop, &fresh, None).await?;
        Ok(true)
    }

    /// A staff member's online token, from the store or by token exchange.
    pub async fn online(&self, claims: &SessionClaims, session_token: &str) -> Result<OnlineToken, TokenError> {
        let shop = &claims.shop;
        if let Some(user_id) = &claims.user_id
            && let Some(token) = self.store.online(shop, user_id).await?
            && token.expires_at - self.config.refresh_skew_secs > self.now()
        {
            return Ok(token);
        }
        let token = self.client.exchange_online(&self.config, shop, session_token, self.now()).await?;
        self.store.save_online(shop, &token).await?;
        Ok(token)
    }

    /// Forgets every token for a shop.
    pub async fn forget(&self, shop: &ShopDomain) -> Result<(), TokenError> {
        self.end_fallback(shop);
        self.store.forget_shop(shop).await?;
        Ok(())
    }

    /// An application-only access token for an installed shop (needs `app_key` in the
    /// config). Cached in memory and renewed a few minutes before it expires. Use it
    /// directly for background work, or let [`fresh_offline`](Self::fresh_offline) fall
    /// back to it when a shop's offline token stops working. Without an app key it
    /// returns [`TokenError::AppKeyMissing`].
    pub async fn app_only_token(&self, shop: &ShopDomain) -> Result<OfflineToken, TokenError> {
        if let Some(entry) = self.app_only_entry(shop)
            && self.now() < entry.renew_at
        {
            return Ok(entry.token);
        }
        let lock = self.lock_for(shop);
        let _guard = lock.lock().await;
        self.app_only_token_unlocked(shop).await
    }

    /// [`app_only_token`](Self::app_only_token) for callers already holding the shop's lock.
    async fn app_only_token_unlocked(&self, shop: &ShopDomain) -> Result<OfflineToken, TokenError> {
        let now = self.now();
        if let Some(entry) = self.app_only_entry(shop)
            && now < entry.renew_at
        {
            return Ok(entry.token);
        }
        let key = self.config.app_key.clone().ok_or(TokenError::AppKeyMissing)?;
        let fresh = self.client.app_only(&self.config, shop, &key, now).await?;
        let token = OfflineToken {
            access_token: fresh.access_token,
            access_expires_at: Some(fresh.expires_at),
            refresh_token: None,
            refresh_expires_at: None,
            scopes: fresh.scopes,
            version: APP_ONLY_VERSION,
        };
        let jitter = {
            let mut byte = [0u8; 1];
            getrandom::fill(&mut byte).map_or(0, |()| i64::from(byte[0]) * 300 / 255)
        };
        let renew_at = (fresh.expires_at - 180 - jitter).max(now + 60);
        let mut cache = self.app_only.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let fallback_from = cache.get(shop).and_then(|e| e.fallback_from);
        cache.insert(shop.clone(), AppOnlyEntry { token: token.clone(), renew_at, fallback_from });
        Ok(token)
    }

    /// Whether `shop` is currently served by application-only tokens because its
    /// offline token stopped working.
    pub fn is_app_only(&self, shop: &ShopDomain) -> bool {
        self.fallback_from(shop).is_some()
    }

    fn app_only_entry(&self, shop: &ShopDomain) -> Option<AppOnlyEntry> {
        self.app_only.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).get(shop).cloned()
    }

    fn fallback_from(&self, shop: &ShopDomain) -> Option<Option<i64>> {
        self.app_only_entry(shop).map(|e| e.fallback_from).filter(Option::is_some)
    }

    fn end_fallback(&self, shop: &ShopDomain) {
        self.app_only.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).remove(shop);
    }

    /// Switches `shop` to application-only tokens when an app key is configured, or
    /// returns `cause`.
    async fn fall_back(
        &self,
        shop: &ShopDomain,
        stored_version: i64,
        cause: TokenError,
    ) -> Result<OfflineToken, TokenError> {
        if self.config.app_key.is_none() {
            return Err(cause);
        }
        tracing::warn!(%shop, "offline token unusable; using an application-only token until the merchant reopens the app");
        {
            let mut cache = self.app_only.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            match cache.get_mut(shop) {
                Some(entry) => entry.fallback_from = Some(stored_version),
                None => {
                    cache.insert(
                        shop.clone(),
                        AppOnlyEntry {
                            token: OfflineToken {
                                access_token: crate::secret::Secret::new(String::new()),
                                access_expires_at: Some(0),
                                refresh_token: None,
                                refresh_expires_at: None,
                                scopes: String::new(),
                                version: APP_ONLY_VERSION,
                            },
                            renew_at: i64::MIN,
                            fallback_from: Some(stored_version),
                        },
                    );
                }
            }
        }
        self.app_only_token_unlocked(shop).await
    }
}
