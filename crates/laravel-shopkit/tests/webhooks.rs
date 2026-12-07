//! Tests for webhook setup: `shopkit:doctor`'s shopify.app.toml checks, unhandled
//! privacy topics, per-shop subscription options, `shopkit:make-webhook`, and the
//! Laravel test helpers in `shopkit-testing`.

#![allow(clippy::unwrap_used, missing_docs)]

use std::sync::{Arc, Mutex};

use laravel::foundation::ApplicationBuilder;
use laravel::prelude::*;
use laravel::testing::prelude::*;
use serde_json::{Value, json};
use shopkit::{ShopDomain, ShopKit, ShopKitServiceProvider, VerifiedShop, WebhookSubscription};
use shopkit_testing::laravel::{ShopKitRequest, send_webhook};
use shopkit_testing::{CLIENT_ID, CLIENT_SECRET, FakeShopify};

const COMPLETE_TOML: &str = r#"
[webhooks]
api_version = "2026-10"

[[webhooks.subscriptions]]
topics = ["app/uninstalled", "app/scopes_update", "app_subscriptions/update", "orders/create"]
uri = "/api/shopkit/webhooks"

[[webhooks.subscriptions]]
compliance_topics = ["customers/data_request", "customers/redact", "shop/redact"]
uri = "/api/shopkit/webhooks"
"#;

async fn shop_name(shop: VerifiedShop) -> String {
    shop.shop().to_string()
}

fn configure(fake: &FakeShopify, provider: ShopKitServiceProvider) -> ApplicationBuilder {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_envs([
            ("APP_URL", "https://app.example"),
            ("DATABASE_URL", "sqlite::memory:"),
            ("SHOPIFY_API_KEY", CLIENT_ID),
            ("SHOPIFY_API_SECRET", CLIENT_SECRET),
            ("SHOPIFY_APP_URL", "https://app.example"),
            ("SHOPIFY_APP_HANDLE", "my-app"),
            ("SHOPKIT_SHOP_BASE_OVERRIDE", fake.base_url().as_str()),
        ])
        .with_providers(move |providers| {
            providers.add(provider.clone());
        })
        .with_routing(|routing, _| {
            routing.api(|route| {
                route.get("/me", shop_name);
            });
        })
        .refresh_database()
}

/// A fresh folder for app configuration files.
fn config_dir(name: &str, files: &[(&str, &str)]) -> String {
    let dir = std::env::temp_dir().join(format!("shopkit-doctor-{}-{name}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    for (file, text) in files {
        std::fs::write(dir.join(file), text).unwrap();
    }
    dir.to_str().unwrap().to_owned()
}

fn orders_only() -> ShopKitServiceProvider {
    ShopKitServiceProvider::new().on_webhook("orders/create", async |_| Ok(()))
}

fn with_privacy_handlers() -> ShopKitServiceProvider {
    orders_only()
        .on_webhook("customers/data_request", async |_| Ok(()))
        .on_webhook("customers/redact", async |_| Ok(()))
}

#[laravel::test]
async fn doctor_warns_about_missing_subscriptions_and_privacy_handlers() {
    let fake = FakeShopify::start().await;
    let app = configure(&fake, orders_only().on_webhook("products/update", async |_| Ok(()))).create();
    let staging = r#"
[[webhooks.subscriptions]]
topics = ["orders/create"]
uri = "/api/shopkit/webhooks"

[[webhooks.subscriptions]]
compliance_topics = ["shop/redact"]
uri = "/api/shopkit/webhooks"
"#;
    let dir = config_dir("missing", &[("shopify.app.toml", COMPLETE_TOML), ("shopify.app.staging.toml", staging)]);
    let result = app.command_args(["shopkit:doctor", "--dir", &dir]).await;
    result
        .assert_error_output_contains("No on_webhook handler for customers/data_request")
        .assert_error_output_contains("No on_webhook handler for customers/redact")
        .assert_error_output_contains("shopify.app.staging.toml: app/uninstalled is not subscribed")
        .assert_error_output_contains(
            "shopify.app.staging.toml: compliance_topics is missing customers/data_request, customers/redact",
        )
        .assert_error_output_contains("shopify.app.staging.toml: no subscription for products/update,")
        .assert_error_output_contains("shopify.app.toml: no subscription for products/update,")
        .assert_error_output_missing("shopify.app.toml: app/uninstalled")
        // The snippet lists every handled topic and points at the relative endpoint.
        .assert_output_contains(
            r#"topics = ["app/uninstalled", "app/scopes_update", "app_subscriptions/update", "orders/create", "products/update"]"#,
        )
        .assert_output_contains(r#"compliance_topics = ["customers/data_request", "customers/redact", "shop/redact"]"#)
        .assert_output_contains(r#"uri = "/api/shopkit/webhooks""#);
}

#[laravel::test]
async fn doctor_is_quiet_about_webhooks_when_everything_is_subscribed() {
    let fake = FakeShopify::start().await;
    let app = configure(&fake, with_privacy_handlers()).create();
    let dir = config_dir("complete", &[("shopify.app.toml", COMPLETE_TOML)]);
    app.command_args(["shopkit:doctor", "--dir", &dir])
        .await
        .assert_error_output_missing("on_webhook")
        .assert_error_output_missing("shopify.app")
        .assert_output_contains("orders/create");
}

#[laravel::test]
async fn doctor_warns_when_there_is_no_app_toml() {
    let fake = FakeShopify::start().await;
    let app = configure(&fake, with_privacy_handlers()).create();
    let dir = config_dir("none", &[]);
    app.command_args(["shopkit:doctor", "--dir", &dir])
        .await
        .assert_error_output_contains("No shopify.app.toml in")
        .assert_output_contains("[[webhooks.subscriptions]]");
}

/// Records the fields of every `WARN` event on this thread.
struct Warnings(Arc<Mutex<Vec<String>>>);

impl tracing::Subscriber for Warnings {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        struct Fields(String);
        impl tracing::field::Visit for Fields {
            fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
                self.0.push_str(&format!("{}={value:?} ", field.name()));
            }
        }
        if *event.metadata().level() == tracing::Level::WARN {
            let mut fields = Fields(String::new());
            event.record(&mut fields);
            self.0.lock().unwrap().push(fields.0);
        }
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

#[laravel::test]
async fn unhandled_privacy_webhooks_are_answered_and_logged_once() {
    const SHOP: &str = "privacy.myshopify.com";
    let fake = FakeShopify::start().await;
    let app = configure(&fake, orders_only()).create();
    let warnings = Arc::new(Mutex::new(Vec::new()));
    let _guard = tracing::subscriber::set_default(Warnings(warnings.clone()));

    let body = json!({ "shop_domain": SHOP, "customer": { "id": 1 } });
    send_webhook(&app, "customers/redact", SHOP, "wh-redact-1", &body).await.assert_ok();
    send_webhook(&app, "customers/data_request", SHOP, "wh-request-1", &body).await.assert_ok();
    send_webhook(&app, "orders/create", SHOP, "wh-order-1", &json!({ "id": 1 })).await.assert_ok();

    let warnings = warnings.lock().unwrap().clone();
    let privacy: Vec<&String> = warnings.iter().filter(|w| w.contains("mandatory privacy topic")).collect();
    assert_eq!(privacy.len(), 2, "{warnings:?}");
    assert!(privacy[0].contains("customers/redact") && privacy[0].contains(SHOP), "{privacy:?}");
    assert!(privacy[1].contains("customers/data_request"), "{privacy:?}");
}

#[laravel::test]
async fn handled_privacy_webhooks_are_not_logged() {
    const SHOP: &str = "handled.myshopify.com";
    let fake = FakeShopify::start().await;
    let app = configure(&fake, with_privacy_handlers()).create();
    let warnings = Arc::new(Mutex::new(Vec::new()));
    let _guard = tracing::subscriber::set_default(Warnings(warnings.clone()));
    send_webhook(&app, "customers/redact", SHOP, "wh-redact-2", &json!({})).await.assert_ok();
    let warnings = warnings.lock().unwrap().clone();
    assert!(!warnings.iter().any(|w| w.contains("mandatory privacy topic")), "{warnings:?}");
}

#[laravel::test]
async fn per_shop_subscriptions_send_their_options() {
    const SHOP: &str = "options.myshopify.com";
    let fake = FakeShopify::start().await;
    let calls = Arc::new(Mutex::new(Vec::<Value>::new()));
    let seen = calls.clone();
    fake.respond_with(move |shop, body| {
        let variables = body["variables"].clone();
        if variables["sub"].is_object() {
            seen.lock().unwrap().push(variables);
            return json!({ "webhookSubscriptionCreate": {
                "webhookSubscription": { "id": "gid://shopify/WebhookSubscription/1" }, "userErrors": [] } });
        }
        json!({ "shop": { "myshopifyDomain": shop } })
    });
    let provider = orders_only()
        .on_webhook("products/update", async |_| Ok(()))
        .register_webhooks(["orders/paid"])
        .register_webhooks([
            WebhookSubscription::new("products/update")
                .filter("vendor:Acme")
                .include_fields(["id", "title"])
                .metafield_namespaces(["custom"]),
            WebhookSubscription::new("orders/fulfilled").uri("pubsub://my-project:shopify-orders"),
            WebhookSubscription::new("orders/cancelled")
                .uri("arn:aws:events:us-east-1::event-source/aws.partner/shopify.com/1/orders"),
        ]);
    let app = configure(&fake, provider).create();
    app.get("/api/me").acting_as_shop(SHOP).await.assert_ok().assert_see(SHOP);

    let calls = calls.lock().unwrap().clone();
    let by_topic = |topic: &str| calls.iter().find(|v| v["topic"] == topic).cloned().unwrap_or(Value::Null);
    assert_eq!(
        by_topic("ORDERS_PAID")["sub"],
        json!({ "uri": "https://app.example/api/shopkit/webhooks", "format": "JSON" })
    );
    assert_eq!(
        by_topic("PRODUCTS_UPDATE")["sub"],
        json!({
            "uri": "https://app.example/api/shopkit/webhooks",
            "format": "JSON",
            "filter": "vendor:Acme",
            "includeFields": ["id", "title"],
            "metafieldNamespaces": ["custom"],
        })
    );
    assert_eq!(by_topic("ORDERS_FULFILLED")["sub"]["uri"], "pubsub://my-project:shopify-orders");
    assert!(by_topic("ORDERS_CANCELLED")["sub"]["uri"].as_str().unwrap().starts_with("arn:aws:events:"));

    // Topics registered per shop stay out of the shopify.app.toml snippet.
    app.command_args(["shopkit:doctor", "--dir", &config_dir("per-shop", &[("shopify.app.toml", COMPLETE_TOML)])])
        .await
        .assert_output_contains(
            r#"topics = ["app/uninstalled", "app/scopes_update", "app_subscriptions/update", "orders/create"]"#,
        )
        .assert_error_output_missing("products/update");
}

#[laravel::test]
async fn make_webhook_prints_a_handler_and_the_toml_lines() {
    let fake = FakeShopify::start().await;
    let app = configure(&fake, orders_only()).create();
    app.command("shopkit:make-webhook orders/paid")
        .await
        .assert_successful()
        .assert_output_contains(r#".on_webhook("orders/paid", async |event| {"#)
        .assert_output_contains("Ok(())")
        .assert_output_contains(
            "[[webhooks.subscriptions]]\ntopics = [\"orders/paid\"]\nuri = \"/api/shopkit/webhooks\"",
        );
    app.command("shopkit:make-webhook customers/redact")
        .await
        .assert_successful()
        .assert_output_contains(r#"compliance_topics = ["customers/redact"]"#);
    for bad in ["ORDERS_PAID", "orders", "orders/paid/now"] {
        app.command(&format!("shopkit:make-webhook {bad}"))
            .await
            .assert_exit_code(1)
            .assert_error_output_contains("is not a webhook topic");
    }
}

#[laravel::test]
async fn install_shop_seeds_tokens_for_jobs() {
    let fake = FakeShopify::start().await;
    let app = configure(&fake, orders_only()).create();
    let shop = ShopDomain::parse("seeded.myshopify.com").unwrap();
    let domain = app
        .scope(async || {
            let shopkit = laravel::resolve::<ShopKit>().await.unwrap();
            shopkit_testing::install_shop(shopkit.tokens(), &shop).await;
            let response = shopkit.admin_for_installed(&shop).graphql("{ shop { myshopifyDomain } }").send().await;
            response.unwrap().data["shop"]["myshopifyDomain"].as_str().unwrap().to_owned()
        })
        .await;
    assert_eq!(domain, "seeded.myshopify.com");
    assert_eq!(fake.exchanges(), 1);
    assert!(fake.current_access_token("seeded.myshopify.com").is_some());
}
