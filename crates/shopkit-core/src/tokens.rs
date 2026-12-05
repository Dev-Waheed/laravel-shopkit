//! Access tokens and where they are stored.
//!
//! Source: <https://shopify.dev/docs/apps/build/authentication-authorization/access-tokens>.
//! Expiring offline tokens last about an hour and come with a refresh token that lasts
//! about 90 days. Each refresh returns a new refresh token, and Shopify keeps only one
//! active expiring offline token per app and store, so refreshes must never race.

use std::collections::HashMap;
use std::sync::Mutex;

use async_trait::async_trait;

use crate::secret::Secret;
use crate::shop::ShopDomain;

/// A shop's offline (app-level) token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfflineToken {
    /// The access token sent as `X-Shopify-Access-Token`.
    pub access_token: Secret,
    /// When the access token expires, in Unix seconds. `None` for a legacy non-expiring token.
    pub access_expires_at: Option<i64>,
    /// The refresh token, for expiring tokens.
    pub refresh_token: Option<Secret>,
    /// When the refresh token expires, in Unix seconds.
    pub refresh_expires_at: Option<i64>,
    /// The granted scopes, comma-separated, as Shopify returns them.
    pub scopes: String,
    /// Bumped on every save. Used to stop two refreshes from overwriting each other.
    pub version: i64,
}

impl OfflineToken {
    /// Whether this is an expiring token (it has an expiry).
    pub fn is_expiring(&self) -> bool {
        self.access_expires_at.is_some()
    }

    /// Whether the access token expires within `skew_secs` of `now`.
    pub fn needs_refresh(&self, now: i64, skew_secs: i64) -> bool {
        self.access_expires_at.is_some_and(|at| at - skew_secs <= now)
    }

    /// Whether the refresh token can still be used at `now`.
    pub fn can_refresh(&self, now: i64) -> bool {
        self.refresh_token.is_some() && self.refresh_expires_at.is_none_or(|at| at > now)
    }
}

/// A staff member's online (user-level) token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnlineToken {
    /// The access token.
    pub access_token: Secret,
    /// When it expires, in Unix seconds.
    pub expires_at: i64,
    /// The staff member's user ID.
    pub user_id: String,
    /// The scopes the token has for this user.
    pub scopes: String,
}

/// What happened to a conditional save.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveOutcome {
    /// The token was written. Carries the new version.
    Saved(i64),
    /// Another writer changed the token first; nothing was written.
    Conflict,
}

/// A storage error. Implementations wrap their own error type.
#[derive(Debug, thiserror::Error)]
#[error("token storage failed: {0}")]
pub struct StoreError(#[source] pub Box<dyn std::error::Error + Send + Sync>);

impl StoreError {
    /// Wraps any error.
    pub fn new(error: impl std::error::Error + Send + Sync + 'static) -> Self {
        Self(Box::new(error))
    }

    /// An error from a message.
    pub fn msg(message: impl Into<String>) -> Self {
        Self(message.into().into())
    }
}

/// Where tokens are kept. Implementations must encrypt tokens at rest.
#[async_trait]
pub trait TokenStore: Send + Sync + std::fmt::Debug {
    /// The shop's offline token, if the app is installed.
    async fn offline(&self, shop: &ShopDomain) -> Result<Option<OfflineToken>, StoreError>;

    /// Saves the shop's offline token.
    ///
    /// With `expected_version: Some(v)`, writes only when the stored version is still `v`
    /// (compare-and-swap), and stores version `v + 1`. With `None`, writes unconditionally
    /// and stores version `stored + 1`, or `1` for a new shop.
    async fn save_offline(
        &self,
        shop: &ShopDomain,
        token: &OfflineToken,
        expected_version: Option<i64>,
    ) -> Result<SaveOutcome, StoreError>;

    /// A staff member's online token.
    async fn online(&self, shop: &ShopDomain, user_id: &str) -> Result<Option<OnlineToken>, StoreError>;

    /// Saves a staff member's online token.
    async fn save_online(&self, shop: &ShopDomain, token: &OnlineToken) -> Result<(), StoreError>;

    /// Deletes every token for the shop, such as after `app/uninstalled`.
    async fn forget_shop(&self, shop: &ShopDomain) -> Result<(), StoreError>;

    /// Keeps a copy of a legacy non-expiring token just before ShopKit exchanges it for
    /// an expiring one. Shopify revokes the legacy token on that exchange, but for seven
    /// days a retry with it returns the same new token pair, so the copy is what lets
    /// [`TokenManager::recover_migration`](crate::TokenManager::recover_migration) undo a
    /// lost migration result without the merchant reinstalling. Stores that keep nothing
    /// (the default) simply cannot recover.
    async fn backup_legacy(&self, shop: &ShopDomain, legacy_token: &Secret) -> Result<(), StoreError> {
        let _ = (shop, legacy_token);
        Ok(())
    }

    /// The legacy token kept by [`backup_legacy`](Self::backup_legacy), if it is recent
    /// enough (seven days) for Shopify to honour a retry.
    async fn legacy_backup(&self, shop: &ShopDomain) -> Result<Option<Secret>, StoreError> {
        let _ = shop;
        Ok(None)
    }

    /// Whether the shop's token is pinned (configured by hand, as for a custom app).
    /// Pinned tokens are never refreshed or migrated.
    fn is_pinned(&self, shop: &ShopDomain) -> bool {
        let _ = shop;
        false
    }
}

/// An in-memory store, for tests and single-process prototypes. Tokens are lost on restart.
#[derive(Debug, Default)]
pub struct MemoryTokenStore {
    offline: Mutex<HashMap<ShopDomain, OfflineToken>>,
    online: Mutex<HashMap<(ShopDomain, String), OnlineToken>>,
    legacy: Mutex<HashMap<ShopDomain, Secret>>,
}

impl MemoryTokenStore {
    /// An empty store.
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl TokenStore for MemoryTokenStore {
    async fn offline(&self, shop: &ShopDomain) -> Result<Option<OfflineToken>, StoreError> {
        Ok(self.offline.lock().map_err(|_| StoreError::msg("poisoned"))?.get(shop).cloned())
    }

    async fn save_offline(
        &self,
        shop: &ShopDomain,
        token: &OfflineToken,
        expected_version: Option<i64>,
    ) -> Result<SaveOutcome, StoreError> {
        let mut map = self.offline.lock().map_err(|_| StoreError::msg("poisoned"))?;
        let current = map.get(shop).map(|t| t.version);
        if let Some(expected) = expected_version
            && current != Some(expected)
        {
            return Ok(SaveOutcome::Conflict);
        }
        let version = current.unwrap_or(0) + 1;
        map.insert(shop.clone(), OfflineToken { version, ..token.clone() });
        Ok(SaveOutcome::Saved(version))
    }

    async fn online(&self, shop: &ShopDomain, user_id: &str) -> Result<Option<OnlineToken>, StoreError> {
        let map = self.online.lock().map_err(|_| StoreError::msg("poisoned"))?;
        Ok(map.get(&(shop.clone(), user_id.to_owned())).cloned())
    }

    async fn save_online(&self, shop: &ShopDomain, token: &OnlineToken) -> Result<(), StoreError> {
        let mut map = self.online.lock().map_err(|_| StoreError::msg("poisoned"))?;
        map.insert((shop.clone(), token.user_id.clone()), token.clone());
        Ok(())
    }

    async fn forget_shop(&self, shop: &ShopDomain) -> Result<(), StoreError> {
        self.offline.lock().map_err(|_| StoreError::msg("poisoned"))?.remove(shop);
        self.online.lock().map_err(|_| StoreError::msg("poisoned"))?.retain(|(s, _), _| s != shop);
        self.legacy.lock().map_err(|_| StoreError::msg("poisoned"))?.remove(shop);
        Ok(())
    }

    async fn backup_legacy(&self, shop: &ShopDomain, legacy_token: &Secret) -> Result<(), StoreError> {
        self.legacy.lock().map_err(|_| StoreError::msg("poisoned"))?.insert(shop.clone(), legacy_token.clone());
        Ok(())
    }

    async fn legacy_backup(&self, shop: &ShopDomain) -> Result<Option<Secret>, StoreError> {
        Ok(self.legacy.lock().map_err(|_| StoreError::msg("poisoned"))?.get(shop).cloned())
    }
}

/// Serves fixed tokens for some shops and delegates everything else. Used for custom
/// (single-store) apps that have an Admin API access token from the store's admin.
#[derive(Debug)]
pub struct StaticTokenStore {
    fixed: HashMap<ShopDomain, OfflineToken>,
    inner: std::sync::Arc<dyn TokenStore>,
}

impl StaticTokenStore {
    /// Wraps `inner`.
    pub fn new(inner: std::sync::Arc<dyn TokenStore>) -> Self {
        Self { fixed: HashMap::new(), inner }
    }

    /// Serves `access_token` for `shop`. It never expires and is never refreshed.
    pub fn with_token(mut self, shop: ShopDomain, access_token: Secret) -> Self {
        self.fixed.insert(
            shop,
            OfflineToken {
                access_token,
                access_expires_at: None,
                refresh_token: None,
                refresh_expires_at: None,
                scopes: String::new(),
                version: 1,
            },
        );
        self
    }
}

#[async_trait]
impl TokenStore for StaticTokenStore {
    async fn offline(&self, shop: &ShopDomain) -> Result<Option<OfflineToken>, StoreError> {
        match self.fixed.get(shop) {
            Some(token) => Ok(Some(token.clone())),
            None => self.inner.offline(shop).await,
        }
    }

    async fn save_offline(
        &self,
        shop: &ShopDomain,
        token: &OfflineToken,
        expected_version: Option<i64>,
    ) -> Result<SaveOutcome, StoreError> {
        if self.fixed.contains_key(shop) {
            return Ok(SaveOutcome::Saved(1));
        }
        self.inner.save_offline(shop, token, expected_version).await
    }

    async fn online(&self, shop: &ShopDomain, user_id: &str) -> Result<Option<OnlineToken>, StoreError> {
        self.inner.online(shop, user_id).await
    }

    async fn save_online(&self, shop: &ShopDomain, token: &OnlineToken) -> Result<(), StoreError> {
        self.inner.save_online(shop, token).await
    }

    async fn forget_shop(&self, shop: &ShopDomain) -> Result<(), StoreError> {
        self.inner.forget_shop(shop).await
    }

    async fn backup_legacy(&self, shop: &ShopDomain, legacy_token: &Secret) -> Result<(), StoreError> {
        self.inner.backup_legacy(shop, legacy_token).await
    }

    async fn legacy_backup(&self, shop: &ShopDomain) -> Result<Option<Secret>, StoreError> {
        self.inner.legacy_backup(shop).await
    }

    fn is_pinned(&self, shop: &ShopDomain) -> bool {
        self.fixed.contains_key(shop) || self.inner.is_pinned(shop)
    }
}
