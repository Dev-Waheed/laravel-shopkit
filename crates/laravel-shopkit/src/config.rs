//! Environment-backed settings.

use laravel::config::Section;

/// ShopKit's settings, read from the environment.
///
/// | Variable | Meaning | Default |
/// | --- | --- | --- |
/// | `SHOPIFY_API_KEY` | The app's client ID | — |
/// | `SHOPIFY_API_SECRET` | The app's client secret | — |
/// | `SHOPIFY_API_SECRET_PREVIOUS` | A rotated-out secret still accepted | — |
/// | `SHOPIFY_APP_KEY_ID` | Key ID of the app's public key, for application-only tokens | — |
/// | `SHOPIFY_APP_PRIVATE_KEY_PATH` | File with the app's private key (PEM) | — |
/// | `SHOPIFY_APP_PRIVATE_KEY` | The private key itself (`\n` for line breaks) | — |
/// | `SHOPIFY_APP_URL` | Public app URL (falls back to `APP_URL`) | — |
/// | `SHOPIFY_API_VERSION` | Admin API version | `2026-10` |
/// | `SHOPIFY_APP_HANDLE` | The app's handle, for the plan page URL | — |
/// | `SHOPIFY_SCOPES` | Scopes for the authorization code install (non-embedded apps) | — |
/// | `SHOPIFY_SHOP_DOMAIN` | Custom (single-store) app: the store, such as `my-store` | — |
/// | `SHOPIFY_ACCESS_TOKEN` | Custom app: the Admin API access token from the store admin | — |
/// | `SHOPIFY_TIMEOUT` | HTTP timeout for Shopify calls, seconds | `30` |
/// | `SHOPKIT_AUTO_MIGRATE_LEGACY` | Move legacy tokens to expiring ones on first use | `true` |
/// | `SHOPKIT_RENEWAL_DAYS` | `shopkit:refresh-tokens` renews refresh tokens expiring within this many days | `14` |
/// | `SHOPKIT_BILLING_DECLINED_URL` | Where to send merchants who decline a charge | the app in the admin |
/// | `SHOPKIT_FREE_FOR_DEV_STORES` | Partner development stores pass plan checks | `false` |
/// | `SHOPKIT_FREE_SHOP_PLANS` | Store plans that pass plan checks, comma-separated (such as `Staff`) | — |
/// | `SHOPKIT_EXTENSION_CORS` | Answer CORS for UI extensions calling `/api/*` | `true` |
/// | `SHOPKIT_CORS_ORIGINS` | Allowed extension origins, comma-separated | `https://extensions.shopifycdn.com` |
/// | `SHOPKIT_DISABLED_ROUTES` | Built-in routes to leave out: `webhooks`, `bounce`, `auth`, `billing` | — |
/// | `SHOPKIT_WEBHOOKS` | Topics to subscribe each new install to, comma-separated | — |
/// | `SHOPKIT_SHOP_APPS` | Per-shop apps: `store=client_id:secret;other=client_id:secret` | — |
/// | `SHOPKIT_BILLING_TEST` | Create legacy Billing API charges as test charges (refused in production) | `false` |
/// | `SHOPKIT_ROUTE_PREFIX` | Prefix for ShopKit's routes inside the `api` group | `shopkit` |
/// | `SHOPKIT_JWT_LEEWAY` | Session token clock leeway, seconds (0–10) | `5` |
/// | `SHOPKIT_REFRESH_SKEW` | Refresh tokens this many seconds early | `300` |
/// | `SHOPKIT_SIGNED_MAX_AGE` | Max age of signed proxy/OAuth requests, seconds | `300` |
/// | `SHOPKIT_BILLING_ALLOW_TEST` | Accept test subscriptions in plan checks (dev and staff stores always pass) | `false` |
/// | `SHOPKIT_BILLING_TRIAL_ONCE` | One free trial per shop across reinstalls (legacy billing) | `true` |
/// | `SHOPKIT_PLAN_CACHE_TTL` | Seconds to remember a shop's active plan between plan checks (`0` turns it off) | `60` |
/// | `SHOPKIT_TOKEN_STORE` | Where tokens live: `database` or `cache` (the Laravel cache, such as Redis) | `database` |
/// | `SHOPKIT_TOKEN_CACHE_STORE` | With `SHOPKIT_TOKEN_STORE=cache`: the cache store's name | the default store |
///
/// The `SHOPIFY_*` names describe what the values are; they match what the Shopify CLI
/// writes for you.
#[derive(Clone, Section)]
pub struct ShopKitConfig {
    /// The app's client ID.
    #[env("SHOPIFY_API_KEY", default = "")]
    pub api_key: String,
    /// The app's client secret.
    #[env("SHOPIFY_API_SECRET", default = "")]
    pub api_secret: String,
    /// A previous client secret, during rotation.
    #[env("SHOPIFY_API_SECRET_PREVIOUS", default = "")]
    pub api_secret_previous: String,
    /// Key ID of the app's public key in the Dev Dashboard, for application-only tokens.
    #[env("SHOPIFY_APP_KEY_ID", default = "")]
    pub app_key_id: String,
    /// The app's private key (PEM; `\n` escapes allowed), for application-only tokens.
    #[env("SHOPIFY_APP_PRIVATE_KEY", default = "")]
    pub app_private_key: String,
    /// A file holding the app's private key (PEM), instead of `SHOPIFY_APP_PRIVATE_KEY`.
    #[env("SHOPIFY_APP_PRIVATE_KEY_PATH", default = "")]
    pub app_private_key_path: String,
    /// Public app URL.
    #[env("SHOPIFY_APP_URL", default = "")]
    pub app_url: String,
    /// Admin API version.
    #[env("SHOPIFY_API_VERSION", default = "2026-10")]
    pub api_version: String,
    /// The app's handle.
    #[env("SHOPIFY_APP_HANDLE", default = "")]
    pub app_handle: String,
    /// Scopes requested by the authorization code install, comma-separated.
    #[env("SHOPIFY_SCOPES", default = "")]
    pub scopes: String,
    /// Create legacy Billing API charges as test charges.
    #[env("SHOPKIT_BILLING_TEST", default = false)]
    pub billing_test: bool,
    /// Custom app: the store.
    #[env("SHOPIFY_SHOP_DOMAIN", default = "")]
    pub shop_domain: String,
    /// Custom app: the Admin API access token.
    #[env("SHOPIFY_ACCESS_TOKEN", default = "")]
    pub access_token: String,
    /// HTTP timeout, seconds.
    #[env("SHOPIFY_TIMEOUT", default = 30)]
    pub timeout: u64,
    /// Migrate legacy tokens on first use.
    #[env("SHOPKIT_AUTO_MIGRATE_LEGACY", default = true)]
    pub auto_migrate_legacy: bool,
    /// Renewal window for dormant shops, days.
    #[env("SHOPKIT_RENEWAL_DAYS", default = 14)]
    pub renewal_days: i64,
    /// Where declined charges go.
    #[env("SHOPKIT_BILLING_DECLINED_URL", default = "")]
    pub billing_declined_url: String,
    /// Free access for development stores.
    #[env("SHOPKIT_FREE_FOR_DEV_STORES", default = false)]
    pub free_for_dev_stores: bool,
    /// Free access by store plan name.
    #[env("SHOPKIT_FREE_SHOP_PLANS", separator = ",")]
    pub free_shop_plans: Vec<String>,
    /// CORS for UI extensions.
    #[env("SHOPKIT_EXTENSION_CORS", default = true)]
    pub extension_cors: bool,
    /// Allowed extension origins.
    #[env("SHOPKIT_CORS_ORIGINS", separator = ",")]
    pub cors_origins: Vec<String>,
    /// Built-in routes to leave out.
    #[env("SHOPKIT_DISABLED_ROUTES", separator = ",")]
    pub disabled_routes: Vec<String>,
    /// Topics to register on install.
    #[env("SHOPKIT_WEBHOOKS", separator = ",")]
    pub webhooks: Vec<String>,
    /// Per-shop app credentials.
    #[env("SHOPKIT_SHOP_APPS", default = "")]
    pub shop_apps: String,
    /// Route prefix inside the `api` group.
    #[env("SHOPKIT_ROUTE_PREFIX", default = "shopkit")]
    pub route_prefix: String,
    /// Session token leeway.
    #[env("SHOPKIT_JWT_LEEWAY", default = 5)]
    pub jwt_leeway: i64,
    /// Refresh skew.
    #[env("SHOPKIT_REFRESH_SKEW", default = 300)]
    pub refresh_skew: i64,
    /// Max age of signed requests.
    #[env("SHOPKIT_SIGNED_MAX_AGE", default = 300)]
    pub signed_max_age: i64,
    /// Give each shop one free trial, however often it reinstalls (legacy billing).
    #[env("SHOPKIT_BILLING_TRIAL_ONCE", default = true)]
    pub billing_trial_once: bool,
    /// Accept test subscriptions.
    #[env("SHOPKIT_BILLING_ALLOW_TEST", default = false)]
    pub billing_allow_test: bool,
    /// Seconds a shop's active plan is remembered between plan checks; `0` turns it off.
    #[env("SHOPKIT_PLAN_CACHE_TTL", default = 60)]
    pub plan_cache_ttl: u64,
    /// Where tokens live: `database` or `cache`.
    #[env("SHOPKIT_TOKEN_STORE", default = "database")]
    pub token_store: String,
    /// The cache store for tokens when `token_store` is `cache`; empty for the default.
    #[env("SHOPKIT_TOKEN_CACHE_STORE", default = "")]
    pub token_cache_store: String,
    /// Test-only: send every shop's API traffic here.
    #[env("SHOPKIT_SHOP_BASE_OVERRIDE", default = "")]
    pub shop_base_override: String,
}

impl std::fmt::Debug for ShopKitConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShopKitConfig")
            .field("api_key", &self.api_key)
            .field("api_secret", &"[redacted]")
            .field("access_token", &"[redacted]")
            .field("shop_apps", &"[redacted]")
            .field("shop_domain", &self.shop_domain)
            .field("app_url", &self.app_url)
            .field("api_version", &self.api_version)
            .field("app_handle", &self.app_handle)
            .field("route_prefix", &self.route_prefix)
            .finish_non_exhaustive()
    }
}

impl ShopKitConfig {
    /// The app key for application-only tokens, if configured.
    pub fn app_key(&self) -> Result<Option<shopkit_core::app_only::AppKey>, String> {
        let pem = if !self.app_private_key.trim().is_empty() {
            self.app_private_key.replace("\\n", "\n")
        } else if !self.app_private_key_path.trim().is_empty() {
            std::fs::read_to_string(self.app_private_key_path.trim())
                .map_err(|e| format!("could not read SHOPIFY_APP_PRIVATE_KEY_PATH: {e}"))?
        } else {
            return Ok(None);
        };
        shopkit_core::app_only::AppKey::from_pem(&self.app_key_id, &pem).map(Some).map_err(|e| e.to_string())
    }

    /// Whether a built-in route group is turned on.
    pub fn route_enabled(&self, name: &str) -> bool {
        !self.disabled_routes.iter().any(|r| r.trim().eq_ignore_ascii_case(name))
    }

    /// The extension origins allowed by CORS.
    pub fn allowed_origins(&self) -> Vec<String> {
        let configured: Vec<String> = self
            .cors_origins
            .iter()
            .map(|o| o.trim().trim_end_matches('/').to_owned())
            .filter(|o| !o.is_empty())
            .collect();
        if configured.is_empty() { vec!["https://extensions.shopifycdn.com".to_owned()] } else { configured }
    }

    /// Parses `SHOPKIT_SHOP_APPS`: `store=client_id:secret;other-store=client_id:secret`.
    pub fn parsed_shop_apps(&self) -> Vec<(String, String, String)> {
        self.shop_apps
            .split(';')
            .filter_map(|entry| {
                let (shop, credentials) = entry.trim().split_once('=')?;
                let (id, secret) = credentials.split_once(':')?;
                Some((shop.trim().to_owned(), id.trim().to_owned(), secret.trim().to_owned()))
            })
            .filter(|(shop, id, secret)| !shop.is_empty() && !id.is_empty() && !secret.is_empty())
            .collect()
    }
}
