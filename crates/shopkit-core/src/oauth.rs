//! Calls to Shopify's token endpoint: token exchange, refresh, migration of legacy
//! tokens, and the authorization code grant.
//!
//! Sources:
//! - <https://shopify.dev/docs/apps/build/authentication-authorization/access-tokens/token-exchange>
//! - <https://shopify.dev/docs/apps/build/authentication-authorization/access-tokens/offline-access-tokens>
//! - <https://shopify.dev/docs/apps/build/authentication-authorization/migrate-to-expiring-offline-access-tokens>
//! - <https://shopify.dev/docs/apps/build/authentication-authorization/access-tokens/authorization-code-grant>

use serde::Deserialize;

use crate::config::AppConfig;
use crate::secret::Secret;
use crate::shop::ShopDomain;
use crate::tokens::{OfflineToken, OnlineToken};

const TOKEN_EXCHANGE: &str = "urn:ietf:params:oauth:grant-type:token-exchange";
const ID_TOKEN: &str = "urn:ietf:params:oauth:token-type:id_token";
const OFFLINE: &str = "urn:shopify:params:oauth:token-type:offline-access-token";
const ONLINE: &str = "urn:shopify:params:oauth:token-type:online-access-token";

/// Why a call to the token endpoint failed. Messages never include tokens.
#[derive(Debug, thiserror::Error)]
pub enum ExchangeError {
    /// Shopify refused the session token, usually because it is stale. The client should
    /// fetch a new one and retry.
    #[error("Shopify rejected the session token")]
    InvalidSubjectToken,
    /// The refresh token is expired, revoked or already used.
    #[error("Shopify rejected the refresh token")]
    InvalidRefreshToken,
    /// Shopify answered with another error.
    #[error("the token endpoint answered {status}: {code}")]
    Rejected {
        /// HTTP status.
        status: u16,
        /// Shopify's `error` code, or `unknown`.
        code: String,
    },
    /// The request did not complete.
    #[error("could not reach the token endpoint: {0}")]
    Transport(String),
    /// The response could not be read.
    #[error("the token endpoint returned an unexpected response")]
    BadResponse,
}

#[derive(Deserialize)]
struct AssociatedUser {
    id: serde_json::Value,
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    #[serde(default)]
    scope: String,
    expires_in: Option<i64>,
    refresh_token: Option<String>,
    refresh_token_expires_in: Option<i64>,
    associated_user_scope: Option<String>,
    associated_user: Option<AssociatedUser>,
}

#[derive(Deserialize)]
struct ErrorBody {
    error: Option<String>,
}

/// Which token to ask for in a token exchange.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestedToken {
    /// An app-level offline token. ShopKit always asks for an expiring one.
    Offline,
    /// A user-level online token.
    Online,
}

/// A client for Shopify's token endpoint.
#[derive(Debug, Clone)]
pub struct TokenClient {
    http: reqwest::Client,
}

impl Default for TokenClient {
    fn default() -> Self {
        Self::new(reqwest::Client::new())
    }
}

impl TokenClient {
    /// Uses the given HTTP client.
    pub fn new(http: reqwest::Client) -> Self {
        Self { http }
    }

    async fn post(
        &self,
        config: &AppConfig,
        shop: &ShopDomain,
        form: &[(&str, &str)],
        refreshing: bool,
    ) -> Result<TokenResponse, ExchangeError> {
        let mut url = config.shop_base(shop);
        url.set_path("/admin/oauth/access_token");
        let mut request = self.http.post(url).header("accept", "application/json").form(form);
        if config.shop_base_override.is_some() {
            // Lets a single fake server stand in for every shop in tests.
            request = request.header("x-shopkit-shop", shop.as_str());
        }
        let response = request.send().await.map_err(|e| ExchangeError::Transport(e.without_url().to_string()))?;
        let status = response.status();
        let bytes = response.bytes().await.map_err(|e| ExchangeError::Transport(e.without_url().to_string()))?;
        if status.is_success() {
            return serde_json::from_slice(&bytes).map_err(|_| ExchangeError::BadResponse);
        }
        let code = serde_json::from_slice::<ErrorBody>(&bytes)
            .ok()
            .and_then(|b| b.error)
            .unwrap_or_else(|| "unknown".to_owned());
        Err(match (status.as_u16(), code.as_str()) {
            (400 | 401, "invalid_subject_token") => ExchangeError::InvalidSubjectToken,
            (400 | 401, "invalid_grant" | "invalid_request") if refreshing => ExchangeError::InvalidRefreshToken,
            (status, _) => ExchangeError::Rejected { status, code },
        })
    }

    /// Exchanges a verified session token for an offline token. Always asks for an
    /// expiring token (`expiring=1`).
    pub async fn exchange_offline(
        &self,
        config: &AppConfig,
        shop: &ShopDomain,
        session_token: &str,
        now: i64,
    ) -> Result<OfflineToken, ExchangeError> {
        let (client_id, client_secret) = config.credentials(shop);
        let form = [
            ("client_id", client_id),
            ("client_secret", client_secret.expose()),
            ("grant_type", TOKEN_EXCHANGE),
            ("subject_token", session_token),
            ("subject_token_type", ID_TOKEN),
            ("requested_token_type", OFFLINE),
            ("expiring", "1"),
        ];
        Ok(offline_from(self.post(config, shop, &form, false).await?, now))
    }

    /// Exchanges a verified session token for an online token for its staff member.
    pub async fn exchange_online(
        &self,
        config: &AppConfig,
        shop: &ShopDomain,
        session_token: &str,
        now: i64,
    ) -> Result<OnlineToken, ExchangeError> {
        let (client_id, client_secret) = config.credentials(shop);
        let form = [
            ("client_id", client_id),
            ("client_secret", client_secret.expose()),
            ("grant_type", TOKEN_EXCHANGE),
            ("subject_token", session_token),
            ("subject_token_type", ID_TOKEN),
            ("requested_token_type", ONLINE),
        ];
        let response = self.post(config, shop, &form, false).await?;
        let user_id = match response.associated_user.map(|u| u.id) {
            Some(serde_json::Value::Number(n)) => n.to_string(),
            Some(serde_json::Value::String(s)) => s,
            _ => return Err(ExchangeError::BadResponse),
        };
        Ok(OnlineToken {
            access_token: Secret::new(response.access_token),
            expires_at: now + response.expires_in.unwrap_or(86_400),
            user_id,
            scopes: response.associated_user_scope.unwrap_or(response.scope),
        })
    }

    /// Uses a refresh token to get a new expiring offline token. The response carries a
    /// new refresh token; the old one stops working.
    pub async fn refresh(
        &self,
        config: &AppConfig,
        shop: &ShopDomain,
        refresh_token: &Secret,
        now: i64,
    ) -> Result<OfflineToken, ExchangeError> {
        let (client_id, client_secret) = config.credentials(shop);
        let form = [
            ("client_id", client_id),
            ("client_secret", client_secret.expose()),
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token.expose()),
        ];
        Ok(offline_from(self.post(config, shop, &form, true).await?, now))
    }

    /// Swaps a legacy non-expiring offline token for an expiring one. This is one-way:
    /// once the new refresh token is used, the legacy token stops working.
    pub async fn migrate_legacy(
        &self,
        config: &AppConfig,
        shop: &ShopDomain,
        legacy_token: &Secret,
        now: i64,
    ) -> Result<OfflineToken, ExchangeError> {
        let (client_id, client_secret) = config.credentials(shop);
        let form = [
            ("client_id", client_id),
            ("client_secret", client_secret.expose()),
            ("grant_type", TOKEN_EXCHANGE),
            ("subject_token", legacy_token.expose()),
            ("subject_token_type", OFFLINE),
            ("requested_token_type", OFFLINE),
            ("expiring", "1"),
        ];
        Ok(offline_from(self.post(config, shop, &form, false).await?, now))
    }

    /// Finishes the authorization code grant, for apps installed outside the Shopify
    /// admin. Verify the redirect's `hmac` and `state` before calling this.
    pub async fn authorization_code(
        &self,
        config: &AppConfig,
        shop: &ShopDomain,
        code: &str,
        now: i64,
    ) -> Result<OfflineToken, ExchangeError> {
        let (client_id, client_secret) = config.credentials(shop);
        let form =
            [("client_id", client_id), ("client_secret", client_secret.expose()), ("code", code), ("expiring", "1")];
        Ok(offline_from(self.post(config, shop, &form, false).await?, now))
    }
}

fn offline_from(response: TokenResponse, now: i64) -> OfflineToken {
    OfflineToken {
        access_token: Secret::new(response.access_token),
        access_expires_at: response.expires_in.map(|s| now + s),
        refresh_token: response.refresh_token.map(Secret::new),
        refresh_expires_at: response.refresh_token_expires_in.map(|s| now + s),
        scopes: response.scope,
        version: 0,
    }
}

/// An application-only access token: about an hour of GraphQL Admin API access, with no
/// refresh token. Get another one the same way when it runs out.
#[derive(Debug, Clone)]
pub struct AppOnlyToken {
    /// The access token.
    pub access_token: Secret,
    /// When it expires (unix seconds).
    pub expires_at: i64,
    /// The scopes the store granted the installation.
    pub scopes: String,
}

impl TokenClient {
    /// Gets an application-only access token for an installed store, signing a fresh
    /// client assertion with `key`. Sends no client secret: Shopify rejects requests
    /// that use two ways to authenticate.
    pub async fn app_only(
        &self,
        config: &AppConfig,
        shop: &ShopDomain,
        key: &crate::app_only::AppKey,
        now: i64,
    ) -> Result<AppOnlyToken, ExchangeError> {
        let client_id = config.client_id_for(shop);
        let assertion =
            key.client_assertion(client_id, shop, now).map_err(|e| ExchangeError::Transport(e.to_string()))?;
        let form = [
            ("grant_type", "client_credentials"),
            ("client_id", client_id),
            ("client_assertion_type", crate::app_only::CLIENT_ASSERTION_TYPE),
            ("client_assertion", assertion.as_str()),
        ];
        let response = self.post(config, shop, &form, false).await?;
        Ok(AppOnlyToken {
            access_token: Secret::new(response.access_token),
            expires_at: now + response.expires_in.unwrap_or(3600),
            scopes: response.scope,
        })
    }
}

/// The URL that asks a merchant to install the app (authorization code grant). Send the
/// browser there top-level. `state` must be a fresh random value that you also store in
/// a cookie and check on the callback.
pub fn authorize_url(config: &AppConfig, shop: &ShopDomain, scopes: &str, redirect_uri: &str, state: &str) -> String {
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("client_id", config.client_id_for(shop))
        .append_pair("scope", scopes)
        .append_pair("redirect_uri", redirect_uri)
        .append_pair("state", state)
        .finish();
    format!("https://{}/admin/oauth/authorize?{query}", shop.as_str())
}
