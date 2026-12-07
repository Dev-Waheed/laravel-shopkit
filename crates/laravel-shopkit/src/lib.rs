//! # ShopKit for Laravel Rust
//!
//! Build apps that run inside the Shopify admin with [Laravel Rust]. One service provider
//! gives you:
//!
//! - [`VerifiedShop`] and [`EmbeddedPage`]: session-token auth for embedded apps, with
//!   token exchange on first load and expiring offline tokens refreshed one at a time.
//! - A webhook endpoint at `/api/shopkit/webhooks` that verifies HMACs over the raw
//!   body, ignores repeated deliveries, handles `app/uninstalled` and the privacy topics,
//!   and queues your handlers.
//! - Authorization code install routes and an install page for non-embedded apps.
//! - GraphQL and REST Admin API clients on every verified shop.
//! - [`Subscribed`] and [`billing::require_plan`] for Shopify App Pricing, free access for
//!   development stores, and legacy Billing API plans with the `legacy-billing` feature.
//! - [`AppProxy`] for signed storefront requests, [`SingleStore`] for custom apps.
//! - Hooks for install, uninstall, login, plan changes and any webhook topic.
//! - [`welcome`]: a starter home page that shows ShopKit is installed and working.
//! - `shopkit:doctor`, `shopkit:make-webhook`, `shopkit:migrate-tokens`, `shopkit:recover-token` and `shopkit:refresh-tokens` commands.
//!
//! Guides: <https://github.com/Dev-Waheed/laravel-shopkit/tree/main/docs>
//!
//! ```ignore
//! use laravel::Application;
//!
//! Application::configure().with_providers(|providers| {
//!     providers.add(
//!         shopkit::ShopKitServiceProvider::new()
//!             .on_webhook("orders/create", async |event| {
//!                 tracing::info!(shop = %event.shop, "new order");
//!                 Ok(())
//!             }),
//!     );
//! })
//! ```
//!
//! ShopKit is an independent open-source project. It is not affiliated with,
//! endorsed by, or sponsored by Shopify Inc. or Laravel Holdings Inc.
//!
//! [Laravel Rust]: https://github.com/laravel/rust

use std::future::Future;
use std::sync::Arc;

use laravel::config::{Config, Env};
use laravel::container::{Container, Registrar};
use laravel::foundation::ServiceProvider;

pub mod app_bridge;
pub mod auth;
pub mod billing;
pub mod clock;
pub mod commands;
pub mod config;
pub mod extensions;
pub mod extract;
mod install;
pub mod jobs;
pub mod routes;
pub mod service;
pub mod shops;
pub mod store;
pub mod welcome;

pub use app_bridge::{APP_BRIDGE_SCRIPT, POLARIS_SCRIPT, app_bridge_head};
#[cfg(feature = "legacy-billing")]
pub use billing::BillingPlan;
pub use billing::Subscribed;
pub use config::ShopKitConfig;
pub use extensions::{ExtensionRequest, FlowAction};
pub use extract::liquid;
pub use extract::{AppProxy, EmbeddedPage, SingleStore, VerifiedShop, top_level_redirect};
pub use service::{InstallEvent, PlanEvent, ShopKit, WebhookEvent};
pub use shopkit_core as core;
#[cfg(feature = "legacy-billing")]
pub use shopkit_core::billing::legacy::Discount;
pub use shopkit_core::webhooks::WebhookSubscription;
pub use shopkit_core::{AdminClient, GraphqlError, GraphqlResponse, Rest, RestError, RestResponse, ShopDomain};
pub use welcome::{welcome, welcome_page};

/// Registers ShopKit with a Laravel Rust application.
#[derive(Debug, Default, Clone)]
pub struct ShopKitServiceProvider {
    hooks: service::Hooks,
}

impl ShopKitServiceProvider {
    /// A provider with no hooks.
    pub fn new() -> Self {
        Self::default()
    }

    /// Runs `handler` in a queued job for every delivery of `topic`, such as
    /// `orders/create` or `customers/redact`. Several handlers may share a topic.
    /// Subscribe to the topic in `shopify.app.toml` too.
    pub fn on_webhook<F, Fut>(mut self, topic: &str, handler: F) -> Self
    where
        F: Fn(WebhookEvent) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = laravel::Result<()>> + Send + 'static,
    {
        self.hooks.add_webhook(topic, handler);
        self
    }

    /// Runs `handler` when a shop uninstalls the app, after ShopKit has deleted its
    /// tokens. Shorthand for `on_webhook("app/uninstalled", ..)`.
    pub fn on_uninstall<F, Fut>(self, handler: F) -> Self
    where
        F: Fn(WebhookEvent) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = laravel::Result<()>> + Send + 'static,
    {
        self.on_webhook(shopkit_core::webhooks::topics::APP_UNINSTALLED, handler)
    }

    /// Subscribes each newly installed shop to these topics over GraphQL, pointing at
    /// ShopKit's webhook endpoint. Prefer `shopify.app.toml` for topics every shop
    /// needs; use this for per-shop or optional topics.
    ///
    /// Pass topics, or [`WebhookSubscription`]s for a filter, a field list, metafield
    /// namespaces or a Pub/Sub or EventBridge destination:
    ///
    /// ```ignore
    /// .register_webhooks(["orders/create"])
    /// .register_webhooks([WebhookSubscription::new("products/update").filter("vendor:Acme").include_fields(["id", "title"])])
    /// ```
    pub fn register_webhooks<I, T>(mut self, topics: I) -> Self
    where
        I: IntoIterator<Item = T>,
        T: Into<WebhookSubscription>,
    {
        self.hooks.register_topics.extend(topics.into_iter().map(Into::into));
        self
    }

    /// Adds a plan for the legacy Billing API routes.
    #[cfg(feature = "legacy-billing")]
    pub fn plan(mut self, plan: BillingPlan) -> Self {
        self.hooks.plans.push(plan);
        self
    }

    /// Gives particular shops a discount when they subscribe, such as a partner or an
    /// early customer. Called with the shop and the plan name each time ShopKit creates
    /// a recurring charge; return `None` for the plan's own discount (if any).
    ///
    /// ```ignore
    /// .discount_for(|shop, _plan| async move {
    ///     (shop.as_str() == "partner-store.myshopify.com").then(|| Discount::percent(50).for_intervals(6))
    /// })
    /// ```
    #[cfg(feature = "legacy-billing")]
    pub fn discount_for<F, Fut>(mut self, lookup: F) -> Self
    where
        F: Fn(shopkit_core::shop::ShopDomain, String) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Option<shopkit_core::billing::legacy::Discount>> + Send + 'static,
    {
        self.hooks.set_discount_lookup(lookup);
        self
    }

    /// Runs `handler` on every verified page load of the embedded app (`EmbeddedPage`),
    /// such as to record "last seen". Errors are logged; the page still loads.
    pub fn on_login<F, Fut>(mut self, handler: F) -> Self
    where
        F: Fn(InstallEvent) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = laravel::Result<()>> + Send + 'static,
    {
        self.hooks.add_login(handler);
        self
    }

    /// Runs `handler` when a shop's plan changes: a verified billing return, or the
    /// `app_subscriptions/update` webhook (subscribe to it in `shopify.app.toml`).
    pub fn on_plan_change<F, Fut>(mut self, handler: F) -> Self
    where
        F: Fn(PlanEvent) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = laravel::Result<()>> + Send + 'static,
    {
        self.hooks.add_plan_changed(handler);
        self
    }

    /// Runs `handler` for `shop/redact`, after ShopKit has deleted the shop's tokens and
    /// marked it redacted. Delete the rest of the shop's data here.
    pub fn on_shop_redact<F, Fut>(self, handler: F) -> Self
    where
        F: Fn(WebhookEvent) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = laravel::Result<()>> + Send + 'static,
    {
        self.on_webhook(shopkit_core::webhooks::topics::SHOP_REDACT, handler)
    }

    /// Creates (or updates) your web pixel on each newly installed shop with these
    /// settings. They must match the pixel's `shopify.extension.toml`. Needs the
    /// `write_pixels` and `read_customer_events` scopes.
    pub fn register_web_pixel(mut self, settings: serde_json::Value) -> Self {
        self.hooks.web_pixel = Some(settings);
        self
    }

    /// Replaces the install page shown when the app is opened with no shop. `render`
    /// gets the form action URL and returns the HTML.
    pub fn login_page<F>(mut self, render: F) -> Self
    where
        F: Fn(&str) -> String + Send + Sync + 'static,
    {
        self.hooks.login_page = Some(Arc::new(render));
        self
    }

    /// Serves `shop` with a different app's credentials, for several custom apps on one
    /// codebase. Same as an entry in `SHOPKIT_SHOP_APPS`.
    pub fn app_for_shop(mut self, shop: &str, client_id: &str, client_secret: &str) -> Self {
        self.hooks.shop_apps.push((shop.to_owned(), client_id.to_owned(), client_secret.to_owned()));
        self
    }

    /// With the `legacy-billing` feature: sends merchants without an active plan to the
    /// confirmation screen for `plan` when they open the app.
    #[cfg(feature = "legacy-billing")]
    pub fn billing_on_install(mut self, plan: &str) -> Self {
        self.hooks.billing_on_install = Some(plan.to_owned());
        self
    }

    /// Schedules `shopkit:refresh-tokens` daily at 03:17, so dormant shops keep their
    /// tokens. Your scheduler must be running (`cargo run -- schedule:work` or cron).
    pub fn schedule_token_renewal(mut self) -> Self {
        self.hooks.schedule_renewal = true;
        self
    }

    /// Runs `handler` the first time a shop gets a token (install or reinstall).
    pub fn on_install<F, Fut>(mut self, handler: F) -> Self
    where
        F: Fn(InstallEvent) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = laravel::Result<()>> + Send + 'static,
    {
        self.hooks.add_install(handler);
        self
    }
}

laravel::db::migrations!(fn migrations = "database/migrations");

impl ServiceProvider for ShopKitServiceProvider {
    fn config(&self, config: &mut Config, env: &Env) {
        config.discover(env!("CARGO_CRATE_NAME"), env);
    }

    fn register(&self, app: &mut Registrar) {
        app.discover(env!("CARGO_CRATE_NAME"));
        app.migrations().add(migrations());
        // `?` on a Shopify call answers 502 Bad Gateway: the request was fine, Shopify
        // was not.
        app.errors()
            .status::<shopkit_core::GraphqlError>(502)
            .status::<shopkit_core::RestError>(502)
            .status::<shopkit_core::TokenError>(502);

        let settings = app.config().section::<ShopKitConfig>().clone();
        let mut hooks = self.hooks.clone();
        hooks.register_topics.extend(
            settings
                .webhooks
                .iter()
                .map(|t| t.trim().to_owned())
                .filter(|t| !t.is_empty())
                .map(WebhookSubscription::from),
        );
        let hooks = Arc::new(hooks);
        app.singleton(move |app| {
            let hooks = hooks.clone();
            async move {
                let settings = app.config().section::<ShopKitConfig>().clone();
                let fallback = app.config().app.url.to_string();
                Ok(ShopKit::build(settings, &fallback, hooks))
            }
        });

        let prefix = settings.route_prefix.clone();
        let (webhooks_on, bounce_on, auth_on) =
            (settings.route_enabled("webhooks"), settings.route_enabled("bounce"), settings.route_enabled("auth"));
        #[cfg(feature = "legacy-billing")]
        let billing_on = settings.route_enabled("billing");
        let webhook_path = routes::webhook_path(&prefix);
        let bounce_path = routes::bounce_path(&prefix);
        let auth_begin = auth::begin_path(&prefix);
        let auth_callback = auth::callback_path(&prefix);
        #[cfg(feature = "legacy-billing")]
        let (subscribe_path, return_path, usage_path) = (
            billing::routes::subscribe_path(&prefix),
            billing::routes::return_path(&prefix),
            billing::routes::usage_path(&prefix),
        );
        app.routing().api(move |route| {
            if webhooks_on {
                route.post(&webhook_path, routes::receive_webhook);
            }
            if auth_on {
                route.get(&auth_begin, auth::begin);
                route.get(&auth_callback, auth::callback);
            }
            #[cfg(feature = "legacy-billing")]
            if billing_on {
                route.get(&subscribe_path, billing::routes::subscribe);
                route.get(&return_path, billing::routes::finish);
                route.post(&usage_path, billing::routes::usage);
            }
        });
        if bounce_on {
            app.routing().web(move |route| {
                route.get(&bounce_path, routes::session_token_bounce);
            });
        }
        if settings.extension_cors {
            app.middleware().prepend(routes::extension_cors);
        }
        if self.hooks.schedule_renewal {
            app.schedule().command("shopkit:refresh-tokens").daily_at("03:17");
        }
        app.middleware().web(|web| {
            web.append(routes::allow_admin_framing);
        });
    }

    async fn boot(&self, app: &Container) -> laravel::Result<()> {
        let shopkit = app.resolve::<ShopKit>().await?;
        let mut problems = shopkit.app_config().problems();
        if app.config().app.env.is_production() && shopkit.settings().billing_test {
            problems.push("SHOPKIT_BILLING_TEST is on in production".to_owned());
        }
        if problems.is_empty() {
            return Ok(());
        }
        let message = format!("ShopKit is misconfigured: {}", problems.join("; "));
        if app.config().app.env.is_production() {
            return Err(laravel::abort_with(500, message));
        }
        tracing::warn!("{message}");
        Ok(())
    }
}
