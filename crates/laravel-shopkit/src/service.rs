//! The `ShopKit` service and the hooks an application registers.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use serde_json::Value;
use shopkit_core::config::AppConfig;
use shopkit_core::oauth::TokenClient;
use shopkit_core::secret::Secret;
use shopkit_core::shop::ShopDomain;
use shopkit_core::tokens::{MemoryTokenStore, StaticTokenStore};
use shopkit_core::webhooks::ReceiptStore;
use shopkit_core::{AdminClient, Throttle, TokenManager};
use url::Url;

use crate::clock::LaravelClock;
use crate::config::ShopKitConfig;
use crate::store::{CacheTokenStore, DatabaseReceiptStore, DatabaseTokenStore};

type BoxFuture = Pin<Box<dyn Future<Output = laravel::Result<()>> + Send + 'static>>;

/// A webhook delivered to one of the application's handlers.
#[derive(Debug, Clone)]
pub struct WebhookEvent {
    /// The topic, such as `orders/create`.
    pub topic: String,
    /// The shop, from the verified delivery.
    pub shop: ShopDomain,
    /// The unique delivery ID.
    pub webhook_id: String,
    /// The event ID shared by deliveries of one merchant action.
    pub event_id: Option<String>,
    /// The JSON payload.
    pub payload: Value,
}

impl WebhookEvent {
    /// A GraphQL client for the shop, when the app is still installed there.
    pub async fn admin(&self) -> laravel::Result<AdminClient> {
        let shopkit = laravel::resolve::<ShopKit>().await?;
        Ok(shopkit.admin_for_installed(&self.shop))
    }
}

/// A plan change, from a billing return or the `app_subscriptions/update` webhook.
#[derive(Debug, Clone)]
pub struct PlanEvent {
    /// The shop.
    pub shop: ShopDomain,
    /// The charge's global ID.
    pub charge_id: String,
    /// Plan name.
    pub plan: String,
    /// New status, such as `ACTIVE`, `CANCELLED` or `FROZEN`.
    pub status: String,
}

/// An installed shop, passed to install hooks.
#[derive(Debug, Clone)]
pub struct InstallEvent {
    /// The shop that just installed (or reinstalled) the app.
    pub shop: ShopDomain,
}

type WebhookHandler = Arc<dyn Fn(WebhookEvent) -> BoxFuture + Send + Sync>;
type InstallHandler = Arc<dyn Fn(InstallEvent) -> BoxFuture + Send + Sync>;
type PlanHandler = Arc<dyn Fn(PlanEvent) -> BoxFuture + Send + Sync>;
#[cfg(feature = "legacy-billing")]
type DiscountLookup = Arc<
    dyn Fn(ShopDomain, String) -> Pin<Box<dyn Future<Output = Option<shopkit_core::billing::legacy::Discount>> + Send>>
        + Send
        + Sync,
>;
pub(crate) type LoginPage = Arc<dyn Fn(&str) -> String + Send + Sync>;

/// The application's hooks.
#[derive(Clone, Default)]
pub struct Hooks {
    pub(crate) webhooks: HashMap<String, Vec<WebhookHandler>>,
    pub(crate) installed: Vec<InstallHandler>,
    pub(crate) login: Vec<InstallHandler>,
    pub(crate) plan_changed: Vec<PlanHandler>,
    pub(crate) register_topics: Vec<shopkit_core::webhooks::WebhookSubscription>,
    pub(crate) schedule_renewal: bool,
    pub(crate) web_pixel: Option<Value>,
    pub(crate) login_page: Option<LoginPage>,
    pub(crate) shop_apps: Vec<(String, String, String)>,
    #[cfg(feature = "legacy-billing")]
    pub(crate) billing_on_install: Option<String>,
    #[cfg(feature = "legacy-billing")]
    pub(crate) plans: Vec<crate::billing::BillingPlan>,
    #[cfg(feature = "legacy-billing")]
    pub(crate) discount_lookup: Option<DiscountLookup>,
}

impl std::fmt::Debug for Hooks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hooks")
            .field("webhook_topics", &self.webhooks.keys().collect::<Vec<_>>())
            .field("install_hooks", &self.installed.len())
            .field("register_topics", &self.register_topics)
            .finish()
    }
}

impl Hooks {
    pub(crate) fn add_webhook<F, Fut>(&mut self, topic: &str, handler: F)
    where
        F: Fn(WebhookEvent) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = laravel::Result<()>> + Send + 'static,
    {
        let handler: WebhookHandler = Arc::new(move |event| Box::pin(handler(event)));
        self.webhooks.entry(topic.to_ascii_lowercase()).or_default().push(handler);
    }

    pub(crate) fn add_install<F, Fut>(&mut self, handler: F)
    where
        F: Fn(InstallEvent) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = laravel::Result<()>> + Send + 'static,
    {
        self.installed.push(Arc::new(move |event| Box::pin(handler(event))));
    }

    pub(crate) fn add_login<F, Fut>(&mut self, handler: F)
    where
        F: Fn(InstallEvent) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = laravel::Result<()>> + Send + 'static,
    {
        self.login.push(Arc::new(move |event| Box::pin(handler(event))));
    }

    pub(crate) fn add_plan_changed<F, Fut>(&mut self, handler: F)
    where
        F: Fn(PlanEvent) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = laravel::Result<()>> + Send + 'static,
    {
        self.plan_changed.push(Arc::new(move |event| Box::pin(handler(event))));
    }

    #[cfg(feature = "legacy-billing")]
    pub(crate) fn set_discount_lookup<F, Fut>(&mut self, lookup: F)
    where
        F: Fn(ShopDomain, String) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Option<shopkit_core::billing::legacy::Discount>> + Send + 'static,
    {
        self.discount_lookup = Some(Arc::new(move |shop, plan| Box::pin(lookup(shop, plan))));
    }

    /// The discount `shop` gets on `plan`, from the app's lookup, if any.
    #[cfg(feature = "legacy-billing")]
    pub(crate) async fn discount_for(
        &self,
        shop: &ShopDomain,
        plan: &str,
    ) -> Option<shopkit_core::billing::legacy::Discount> {
        let lookup = self.discount_lookup.as_ref()?;
        lookup(shop.clone(), plan.to_owned()).await
    }

    pub(crate) async fn run_login(&self, event: InstallEvent) {
        for handler in &self.login {
            if let Err(error) = handler(event.clone()).await {
                tracing::error!(%error, shop = %event.shop, "a login hook failed");
            }
        }
    }

    pub(crate) async fn run_plan_changed(&self, event: PlanEvent) {
        // Every plan change (webhook or billing return) passes here, so cached plan checks
        // for the shop end with it.
        crate::billing::forget_cached_plan(&event.shop).await;
        for handler in &self.plan_changed {
            if let Err(error) = handler(event.clone()).await {
                tracing::error!(%error, shop = %event.shop, "a plan change hook failed");
            }
        }
    }

    pub(crate) fn has_webhook_handler(&self, topic: &str) -> bool {
        self.webhooks.get(&topic.to_ascii_lowercase()).is_some_and(|h| !h.is_empty())
    }

    pub(crate) async fn run_webhook(&self, event: WebhookEvent) -> laravel::Result<()> {
        for handler in self.webhooks.get(&event.topic.to_ascii_lowercase()).into_iter().flatten() {
            handler(event.clone()).await?;
        }
        Ok(())
    }

    pub(crate) async fn run_installed(&self, event: InstallEvent) -> laravel::Result<()> {
        for handler in &self.installed {
            handler(event.clone()).await?;
        }
        Ok(())
    }
}

/// ShopKit's shared state, registered as a singleton. Handlers usually use the
/// extractors instead; inject `Inject<ShopKit>` in jobs and commands.
#[derive(Debug)]
pub struct ShopKit {
    pub(crate) settings: ShopKitConfig,
    pub(crate) manager: TokenManager,
    pub(crate) http: reqwest::Client,
    pub(crate) throttle: Throttle,
    pub(crate) receipts: Arc<dyn ReceiptStore>,
    pub(crate) hooks: Arc<Hooks>,
    pub(crate) single_store: Option<ShopDomain>,
}

impl ShopKit {
    pub(crate) fn build(settings: ShopKitConfig, fallback_app_url: &str, hooks: Arc<Hooks>) -> Self {
        let app_url = [settings.app_url.as_str(), fallback_app_url]
            .into_iter()
            .find_map(|candidate| Url::parse(candidate).ok())
            .unwrap_or_else(|| Url::parse("https://localhost").expect("static URL"));
        let mut config = AppConfig::new(settings.api_key.clone(), Secret::new(settings.api_secret.clone()), app_url);
        if !settings.api_secret_previous.is_empty() {
            config.previous_client_secret = Some(Secret::new(settings.api_secret_previous.clone()));
        }
        config.api_version = settings.api_version.clone();
        config.jwt_leeway_secs = settings.jwt_leeway;
        config.refresh_skew_secs = settings.refresh_skew;
        config.signed_request_max_age_secs = settings.signed_max_age;
        config.shop_base_override = Url::parse(&settings.shop_base_override).ok();
        config.auto_migrate_legacy = settings.auto_migrate_legacy;
        match settings.app_key() {
            Ok(Some(key)) => config.app_key = Some(Arc::new(key)),
            Ok(None) => {}
            Err(error) => tracing::error!(%error, "application-only tokens are off"),
        }
        for (shop, client_id, secret) in settings.parsed_shop_apps().into_iter().chain(hooks.shop_apps.iter().cloned())
        {
            match ShopDomain::normalize(&shop) {
                Ok(shop) => {
                    config
                        .shop_apps
                        .insert(shop, shopkit_core::AppCredentials { client_id, client_secret: Secret::new(secret) });
                }
                Err(error) => tracing::error!(%error, "ignoring a per-shop app with an invalid store"),
            }
        }

        let http = reqwest::Client::builder()
            .user_agent(concat!("shopkit/", env!("CARGO_PKG_VERSION")))
            .timeout(std::time::Duration::from_secs(settings.timeout.clamp(1, 300)))
            .build()
            .unwrap_or_default();

        // Custom (single-store) apps: a configured Admin API token for one store.
        let single_store = (!settings.shop_domain.is_empty() && !settings.access_token.is_empty())
            .then(|| ShopDomain::normalize(&settings.shop_domain).ok())
            .flatten();
        let persistent: Arc<dyn shopkit_core::TokenStore> = match settings.token_store.trim() {
            "cache" => Arc::new(CacheTokenStore::new(Some(settings.token_cache_store.clone()))),
            "" | "database" => Arc::new(DatabaseTokenStore),
            other => {
                tracing::error!(store = other, "unknown SHOPKIT_TOKEN_STORE; using the database");
                Arc::new(DatabaseTokenStore)
            }
        };
        let store: Arc<dyn shopkit_core::TokenStore> = match &single_store {
            Some(shop) => Arc::new(
                StaticTokenStore::new(persistent).with_token(shop.clone(), Secret::new(settings.access_token.clone())),
            ),
            None => persistent,
        };
        let manager =
            TokenManager::new(Arc::new(config), store, TokenClient::new(http.clone()), Arc::new(LaravelClock));
        Self {
            settings,
            manager,
            http,
            throttle: Throttle::default(),
            receipts: Arc::new(DatabaseReceiptStore),
            hooks,
            single_store,
        }
    }

    /// The app settings.
    pub fn app_config(&self) -> &AppConfig {
        self.manager.config()
    }

    /// The environment settings.
    pub fn settings(&self) -> &ShopKitConfig {
        &self.settings
    }

    /// The token manager.
    pub fn tokens(&self) -> &TokenManager {
        &self.manager
    }

    /// A GraphQL client for a shop that installed the app. Only pass a shop that came
    /// from a trusted source, such as a verified webhook, a queued job you dispatched,
    /// or your own database; never a shop taken from request input.
    pub fn admin_for_installed(&self, shop: &ShopDomain) -> AdminClient {
        AdminClient::for_established_shop(shop.clone(), self.manager.clone(), self.http.clone(), self.throttle.clone())
    }

    /// A client that sends `token` (such as a staff member's online token) instead of
    /// the shop's offline token. The token is used as given: it is never refreshed.
    pub(crate) fn admin_with_token(&self, shop: &ShopDomain, token: Secret) -> AdminClient {
        let store = StaticTokenStore::new(Arc::new(MemoryTokenStore::new())).with_token(shop.clone(), token);
        let manager = TokenManager::new(
            Arc::new(self.app_config().clone()),
            Arc::new(store),
            TokenClient::new(self.http.clone()),
            Arc::new(LaravelClock),
        );
        AdminClient::for_established_shop(shop.clone(), manager, self.http.clone(), self.throttle.clone())
    }

    /// The configured store of a custom (single-store) app, when `SHOPIFY_SHOP_DOMAIN` and
    /// `SHOPIFY_ACCESS_TOKEN` are set.
    pub fn single_store(&self) -> Option<&ShopDomain> {
        self.single_store.as_ref()
    }

    /// A GraphQL and REST client for the custom app's store.
    pub fn single_store_admin(&self) -> Option<AdminClient> {
        self.single_store.as_ref().map(|shop| self.admin_for_installed(shop))
    }

    /// The free-access rules from the environment.
    pub fn free_access(&self) -> shopkit_core::billing::FreeAccess {
        shopkit_core::billing::FreeAccess {
            development_stores: self.settings.free_for_dev_stores,
            shop_plans: self
                .settings
                .free_shop_plans
                .iter()
                .map(|p| p.trim().to_owned())
                .filter(|p| !p.is_empty())
                .collect(),
        }
    }

    /// Where Shopify should send webhooks: `<app url>/api/<prefix>/webhooks`.
    pub fn webhook_url(&self) -> String {
        let base = self.app_config().app_url.as_str().trim_end_matches('/');
        format!("{base}/api/{}/webhooks", self.settings.route_prefix.trim_matches('/'))
    }
}
