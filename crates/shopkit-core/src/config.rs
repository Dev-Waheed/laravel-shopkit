//! App credentials and settings.

use std::collections::HashMap;

use url::Url;

use crate::secret::Secret;
use crate::shop::ShopDomain;

/// The Admin API version used when none is configured. Shopify releases a version each
/// quarter and supports each for at least 12 months.
pub const DEFAULT_API_VERSION: &str = "2026-10";

/// One app's client ID and secret.
#[derive(Debug, Clone)]
pub struct AppCredentials {
    /// Client ID (API key).
    pub client_id: String,
    /// Client secret.
    pub client_secret: Secret,
}

/// Everything ShopKit needs to know about the app.
#[derive(Debug, Clone)]
pub struct AppConfig {
    /// The app's client ID (API key).
    pub client_id: String,
    /// The app's client secret.
    pub client_secret: Secret,
    /// A previous client secret that is still accepted while a rotation is in progress.
    pub previous_client_secret: Option<Secret>,
    /// The public URL the app is served from.
    pub app_url: Url,
    /// The Admin API version, such as `2026-10`.
    pub api_version: String,
    /// Clock leeway for session tokens, in seconds (0–10).
    pub jwt_leeway_secs: i64,
    /// Refresh an expiring offline token this many seconds before it expires.
    pub refresh_skew_secs: i64,
    /// Maximum age of a signed app proxy or OAuth request, in seconds.
    pub signed_request_max_age_secs: i64,
    /// Move a legacy non-expiring token to an expiring one the first time it is used.
    /// Fails open: if the migration fails, the legacy token keeps working.
    pub auto_migrate_legacy: bool,
    /// Send every shop's API traffic to this base URL instead of `https://<shop>`.
    /// Only for tests against a fake Shopify server.
    pub shop_base_override: Option<Url>,
    /// Per-shop app credentials, for several custom apps served by one codebase. Shops
    /// not listed use `client_id` and `client_secret`.
    pub shop_apps: HashMap<ShopDomain, AppCredentials>,
    /// The app's private key for application-only access tokens. When set, a shop whose
    /// offline token can no longer be used keeps working through an application-only
    /// token instead of waiting for the merchant to reopen the app.
    pub app_key: Option<std::sync::Arc<crate::app_only::AppKey>>,
}

impl AppConfig {
    /// Settings with ShopKit's defaults.
    pub fn new(client_id: impl Into<String>, client_secret: impl Into<Secret>, app_url: Url) -> Self {
        Self {
            client_id: client_id.into(),
            client_secret: client_secret.into(),
            previous_client_secret: None,
            app_url,
            api_version: DEFAULT_API_VERSION.to_owned(),
            jwt_leeway_secs: 5,
            refresh_skew_secs: 300,
            signed_request_max_age_secs: 300,
            auto_migrate_legacy: true,
            shop_base_override: None,
            shop_apps: HashMap::new(),
            app_key: None,
        }
    }

    /// The secrets that may sign incoming requests: the current one, the previous one,
    /// and those of any per-shop apps.
    pub fn signing_secrets(&self) -> Vec<&Secret> {
        let mut secrets = vec![&self.client_secret];
        if let Some(previous) = self.previous_client_secret.as_ref().filter(|s| !s.is_empty()) {
            secrets.push(previous);
        }
        secrets.extend(self.shop_apps.values().map(|app| &app.client_secret));
        secrets
    }

    /// The client ID and secret used for `shop`.
    pub fn credentials(&self, shop: &ShopDomain) -> (&str, &Secret) {
        match self.shop_apps.get(shop) {
            Some(app) => (app.client_id.as_str(), &app.client_secret),
            None => (self.client_id.as_str(), &self.client_secret),
        }
    }

    /// The client ID (API key) used for `shop`, for App Bridge's `shopify-api-key` tag
    /// and admin links.
    pub fn client_id_for(&self, shop: &ShopDomain) -> &str {
        self.credentials(shop).0
    }

    fn verifier_for(&self, shop: Option<&ShopDomain>) -> crate::session_token::SessionTokenVerifier {
        match shop.and_then(|s| self.shop_apps.get(s)) {
            Some(app) => crate::session_token::SessionTokenVerifier::new(&app.client_id, app.client_secret.clone())
                .with_leeway(self.jwt_leeway_secs),
            None => self.session_token_verifier(),
        }
    }

    /// Verifies an admin session token with the right app's credentials.
    pub fn verify_session_token(
        &self,
        token: &str,
        now: i64,
    ) -> Result<crate::session_token::SessionClaims, crate::session_token::JwtReason> {
        let shop = crate::session_token::peek_shop(token);
        self.verifier_for(shop.as_ref()).verify(token, now)
    }

    /// Verifies a checkout, customer account, POS or admin extension token with the
    /// right app's credentials.
    pub fn verify_extension_token(
        &self,
        token: &str,
        now: i64,
    ) -> Result<crate::session_token::ExtensionClaims, crate::session_token::JwtReason> {
        let shop = crate::session_token::peek_shop(token);
        self.verifier_for(shop.as_ref()).verify_extension(token, now)
    }

    /// The base URL for a shop's API: `https://<shop>`, or the test override.
    pub fn shop_base(&self, shop: &ShopDomain) -> Url {
        match &self.shop_base_override {
            Some(base) => base.clone(),
            None => Url::parse(&shop.origin()).expect("a ShopDomain is always a valid host"),
        }
    }

    /// Checks the settings, returning every problem found.
    pub fn problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
        if self.client_id.trim().is_empty() {
            problems.push("the client ID (SHOPIFY_API_KEY) is empty".to_owned());
        }
        if self.client_secret.is_empty() {
            problems.push("the client secret (SHOPIFY_API_SECRET) is empty".to_owned());
        }
        if self.app_url.scheme() != "https" && self.app_url.host_str() != Some("localhost") {
            problems.push("the app URL must use https".to_owned());
        }
        let version_ok = self.api_version == "unstable"
            || (self.api_version.len() == 7
                && self.api_version.as_bytes()[4] == b'-'
                && self.api_version[..4].bytes().all(|b| b.is_ascii_digit())
                && matches!(&self.api_version[5..], "01" | "04" | "07" | "10"));
        if !version_ok {
            problems.push(format!("`{}` is not an Admin API version such as 2026-10", self.api_version));
        }
        problems
    }

    /// The session token verifier for this app.
    pub fn session_token_verifier(&self) -> crate::session_token::SessionTokenVerifier {
        let mut verifier = crate::session_token::SessionTokenVerifier::new(&self.client_id, self.client_secret.clone())
            .with_leeway(self.jwt_leeway_secs);
        if let Some(previous) = &self.previous_client_secret {
            verifier = verifier.with_previous_secret(previous.clone());
        }
        verifier
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn validates_settings() {
        let ok = AppConfig::new("id", "secret", Url::parse("https://app.example").unwrap());
        assert!(ok.problems().is_empty());

        let mut bad = AppConfig::new("", "", Url::parse("http://app.example").unwrap());
        bad.api_version = "2026-11".into();
        assert_eq!(bad.problems().len(), 4);
    }
}
