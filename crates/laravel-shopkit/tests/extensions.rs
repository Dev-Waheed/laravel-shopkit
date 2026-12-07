//! Tests for extension support (CORS, extension tokens, Flow, web pixels), per-shop apps,
//! grandfathered shops, route toggles, env-configured registration and the legacy
//! billing extras.

#![allow(clippy::unwrap_used, missing_docs)]

use std::sync::Mutex;

use laravel::axum::http::Method;
use laravel::foundation::ApplicationBuilder;
use laravel::prelude::*;
use laravel::testing::prelude::*;
use serde_json::{Value, json};
use shopkit::{
    EmbeddedPage, ExtensionRequest, FlowAction, ShopDomain, ShopKitServiceProvider, Subscribed, VerifiedShop,
};
use shopkit_testing::{
    CLIENT_ID, CLIENT_SECRET, FakeShopify, SECOND_CLIENT_ID, SECOND_CLIENT_SECRET, mint_extension_token,
    mint_pos_token, mint_session_token, mint_session_token_with, signed_flow_action, signed_webhook,
};

static REDACTED: Mutex<Vec<String>> = Mutex::new(Vec::new());

async fn home(page: EmbeddedPage) -> String {
    format!("Hello {}", page.shop.shop())
}

async fn checkout_data(request: ExtensionRequest) -> String {
    format!("{} {}", request.shop(), request.customer_id().unwrap_or("guest"))
}

async fn pos_data(request: ExtensionRequest) -> String {
    format!("{} staff={} user={}", request.shop(), request.is_staff_token(), request.user_id().unwrap_or("-"))
}

async fn me(shop: VerifiedShop) -> String {
    shop.shop().to_string()
}

async fn reports(paid: Subscribed) -> String {
    paid.subscription.name
}

async fn flow(action: FlowAction) -> laravel::axum::response::Response {
    if action.properties()["fail"] == true {
        return FlowAction::fail("Nope");
    }
    laravel::axum::response::IntoResponse::into_response(format!(
        "ran {} for {}",
        action.run_id().unwrap_or_default(),
        action.shop
    ))
}

fn api(body: &Value) -> Value {
    let query = body["query"].as_str().unwrap_or_default();
    if query.contains("ShopKitWebPixel") {
        json!({ "webPixel": null })
    } else if query.contains("webPixelCreate") {
        json!({ "webPixelCreate": { "webPixel": { "id": "gid://shopify/WebPixel/1" }, "userErrors": [] } })
    } else if query.contains("webhookSubscriptionCreate") {
        json!({ "webhookSubscriptionCreate": { "webhookSubscription": { "id": "1" }, "userErrors": [] } })
    } else if query.contains("ShopKitUsageLine") {
        json!({ "currentAppInstallation": { "activeSubscriptions": [{ "status": "ACTIVE", "lineItems": [
            { "id": "gid://shopify/AppSubscriptionLineItem/1", "plan": { "pricingDetails": { "__typename": "AppRecurringPricing" } } },
            { "id": "gid://shopify/AppSubscriptionLineItem/2", "plan": { "pricingDetails": { "__typename": "AppUsagePricing" } } }
        ]}]}})
    } else if query.contains("appUsageRecordCreate") {
        json!({ "appUsageRecordCreate": { "appUsageRecord": { "id": "gid://shopify/AppUsageRecord/9" }, "userErrors": [] } })
    } else if query.contains("currentAppInstallation") {
        json!({ "currentAppInstallation": { "activeSubscriptions": [] } })
    } else if query.contains("appSubscriptionCreate") {
        json!({ "appSubscriptionCreate": {
            "confirmationUrl": "https://shop.example/confirm-charge",
            "appSubscription": { "id": "gid://shopify/AppSubscription/1" },
            "userErrors": []
        }})
    } else {
        json!({})
    }
}

fn configure(fake: &FakeShopify, extra: &[(&str, &str)]) -> ApplicationBuilder {
    let mut envs: Vec<(String, String)> = [
        ("APP_URL", "https://app.example"),
        ("DATABASE_URL", "sqlite::memory:"),
        ("SHOPIFY_API_KEY", CLIENT_ID),
        ("SHOPIFY_API_SECRET", CLIENT_SECRET),
        ("SHOPIFY_APP_URL", "https://app.example"),
        ("SHOPIFY_APP_HANDLE", "my-app"),
        ("SHOPKIT_SHOP_BASE_OVERRIDE", fake.base_url().as_str()),
    ]
    .iter()
    .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
    .collect();
    envs.extend(extra.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())));
    let provider = ShopKitServiceProvider::new()
        .register_web_pixel(json!({ "accountID": "123" }))
        .login_page(|action| format!("<h1>Custom install</h1><form action=\"{action}\"></form>"))
        .on_shop_redact(async |event| {
            REDACTED.lock().unwrap().push(event.shop.to_string());
            Ok(())
        });
    #[cfg(feature = "legacy-billing")]
    let provider = provider.plan(shopkit::BillingPlan::monthly("Pro", "9.99", "USD").usage("100.00", "per order"));
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_envs(envs)
        .with_providers(move |providers| {
            providers.add(provider.clone());
        })
        .with_routing(|routing, _| {
            routing.web(|route| {
                route.get("/", home);
            });
            routing.api(|route| {
                route.get("/checkout-data", checkout_data);
                route.get("/pos-data", pos_data);
                route.get("/me", me);
                route.get("/reports", reports);
                route.post("/flow/tag-order", flow);
            });
        })
        .refresh_database()
}

fn now() -> i64 {
    laravel::now().timestamp().as_second()
}

#[laravel::test]
async fn extensions_get_cors_for_shopify_origins_only() {
    let fake = FakeShopify::start().await;
    let app = configure(&fake, &[]).create();
    app.request(Method::OPTIONS, "/api/checkout-data")
        .header("origin", "https://extensions.shopifycdn.com")
        .header("access-control-request-method", "GET")
        .header("access-control-request-headers", "authorization")
        .await
        .assert_status(204)
        .assert_header("access-control-allow-origin", "https://extensions.shopifycdn.com")
        .assert_header_contains("access-control-allow-headers", "Authorization");

    let token = app.scope(async || mint_extension_token("cool.myshopify.com", None, now(), 300)).await;
    app.get("/api/checkout-data")
        .header("origin", "https://extensions.shopifycdn.com")
        .token(&token)
        .await
        .assert_ok()
        .assert_header("access-control-allow-origin", "https://extensions.shopifycdn.com");

    let response = app.get("/api/checkout-data").header("origin", "https://evil.example").token(&token).await;
    assert_ne!(response.header("access-control-allow-origin"), Some("https://evil.example"));
}

#[laravel::test]
async fn checkout_and_customer_account_tokens_are_verified() {
    let fake = FakeShopify::start().await;
    let app = configure(&fake, &[]).create();
    let (customer, guest, admin, expired) = app
        .scope(async || {
            (
                mint_extension_token("cool.myshopify.com", Some("gid://shopify/Customer/7"), now(), 300),
                mint_extension_token("cool.myshopify.com", None, now(), 300),
                mint_session_token("cool.myshopify.com", "42", now(), 60),
                mint_extension_token("cool.myshopify.com", None, now() - 600, 300),
            )
        })
        .await;
    app.get("/api/checkout-data")
        .token(&customer)
        .await
        .assert_ok()
        .assert_see("cool.myshopify.com gid://shopify/Customer/7");
    app.get("/api/checkout-data").token(&guest).await.assert_ok().assert_see("guest");
    app.get("/api/checkout-data").token(&admin).await.assert_ok();
    app.get("/api/checkout-data").token(&expired).await.assert_unauthorized();
    app.get("/api/checkout-data").await.assert_unauthorized();
    // An extension token is not an admin session token.
    app.get("/api/me").token(&guest).await.assert_unauthorized();
}

#[laravel::test]
async fn flow_actions_are_signed() {
    let fake = FakeShopify::start().await;
    let app = configure(&fake, &[]).create();
    let send = |headers: Vec<(String, String)>, body: Vec<u8>| {
        let mut request = app.post("/api/flow/tag-order").body(body);
        for (name, value) in headers {
            request = request.header(&name, value);
        }
        request
    };
    let (headers, body) = signed_flow_action("cool.myshopify.com", "tag-order", "run-1", &json!({ "tag": "vip" }));
    send(headers.clone(), body.clone()).await.assert_ok().assert_see("ran run-1 for cool.myshopify.com");
    let mut tampered = body.clone();
    tampered.push(b' ');
    send(headers, tampered).await.assert_unauthorized();
    let (headers, body) = signed_flow_action("cool.myshopify.com", "tag-order", "run-2", &json!({ "fail": true }));
    send(headers, body).await.assert_status(422).assert_see("Nope");
}

#[laravel::test]
async fn new_installs_get_the_web_pixel_and_env_webhooks() {
    const SHOP: &str = "pixel.myshopify.com";
    let fake = FakeShopify::start().await;
    let calls = std::sync::Arc::new(Mutex::new(Vec::<Value>::new()));
    let seen = calls.clone();
    fake.respond_with(move |_, body| {
        seen.lock().unwrap().push(body["variables"].clone());
        api(body)
    });
    let app = configure(&fake, &[("SHOPKIT_WEBHOOKS", "products/update")]).create();
    let token = app.scope(async || mint_session_token(SHOP, "1", now(), 60)).await;
    app.get(format!("/?embedded=1&shop={SHOP}&id_token={token}")).await.assert_ok();
    let calls = calls.lock().unwrap().clone();
    assert!(calls.iter().any(|v| v["topic"] == "PRODUCTS_UPDATE"), "{calls:?}");
    assert!(calls.iter().any(|v| v["webPixel"]["settings"] == r#"{"accountID":"123"}"#), "{calls:?}");
}

#[laravel::test]
async fn several_custom_apps_can_share_one_codebase() {
    const OTHER: &str = "client-two.myshopify.com";
    let fake = FakeShopify::start().await;
    let apps = format!("client-two={SECOND_CLIENT_ID}:{SECOND_CLIENT_SECRET}");
    let app = configure(&fake, &[("SHOPKIT_SHOP_APPS", &apps)]).create();
    let (right, wrong) = app
        .scope(async || {
            (
                mint_session_token_with(SECOND_CLIENT_ID, SECOND_CLIENT_SECRET, OTHER, "1", now(), 60),
                mint_session_token(OTHER, "1", now(), 60),
            )
        })
        .await;
    app.get("/api/me").token(&right).await.assert_ok().assert_see(OTHER);
    assert_eq!(fake.exchanges(), 1, "exchanged with the second app's credentials");
    app.get("/api/me").token(&wrong).await.assert_unauthorized();
    // The bounce page uses that shop's API key.
    app.get(format!("/shopkit/session-token?shop={OTHER}&shopify-reload=https%3A%2F%2Fapp.example%2F"))
        .await
        .assert_ok()
        .assert_see(SECOND_CLIENT_ID);
}

#[laravel::test]
async fn grandfathered_shops_pass_plan_checks() {
    const SHOP: &str = "early.myshopify.com";
    let fake = FakeShopify::start().await;
    fake.respond_with(|_, body| api(body));
    let app = configure(&fake, &[]).create();
    let token = app.scope(async || mint_session_token(SHOP, "1", now(), 60)).await;
    app.get("/api/reports").token(&token).await.assert_status(402);
    app.scope(async || shopkit::shops::set_grandfathered(&ShopDomain::parse(SHOP).unwrap(), true).await.unwrap()).await;
    app.get("/api/reports").token(&token).await.assert_ok().assert_see("Grandfathered");
}

#[laravel::test]
async fn built_in_routes_can_be_turned_off() {
    let fake = FakeShopify::start().await;
    let app = configure(&fake, &[("SHOPKIT_DISABLED_ROUTES", "webhooks,auth")]).create();
    let (headers, body) = signed_webhook("orders/create", "a.myshopify.com", "wh-off", &json!({}));
    let mut request = app.post("/api/shopkit/webhooks").body(body);
    for (name, value) in headers {
        request = request.header(&name, value);
    }
    request.await.assert_client_error();
    app.get("/api/shopkit/auth?shop=a.myshopify.com").await.assert_not_found();
}

#[laravel::test]
async fn custom_install_page_and_shop_redact_hook() {
    let fake = FakeShopify::start().await;
    let app = configure(&fake, &[]).create();
    app.get("/").await.assert_ok().assert_see("Custom install").assert_see("/api/shopkit/auth");

    let (headers, body) = signed_webhook("shop/redact", "gone.myshopify.com", "wh-redact", &json!({}));
    let mut request = app.post("/api/shopkit/webhooks").body(body);
    for (name, value) in headers {
        request = request.header(&name, value);
    }
    request.await.assert_ok();
    assert!(REDACTED.lock().unwrap().iter().any(|s| s == "gone.myshopify.com"));
}

#[cfg(feature = "legacy-billing")]
#[laravel::test]
async fn usage_charges_upgrades_and_billing_on_install() {
    const SHOP: &str = "usage.myshopify.com";
    let fake = FakeShopify::start().await;
    fake.respond_with(|_, body| api(body));
    let app = configure(&fake, &[]).create();
    let token = app.scope(async || mint_session_token(SHOP, "1", now(), 60)).await;

    app.post("/api/shopkit/billing/usage")
        .token(&token)
        .json(json!({ "description": "3 orders", "amount": "0.30" }))
        .await
        .assert_created()
        .assert_see("gid://shopify/AppUsageRecord/9");
    let vars = fake.last_variables().unwrap();
    assert_eq!(vars["id"], "gid://shopify/AppSubscriptionLineItem/2");
    assert_eq!(vars["price"]["amount"], "0.30");

    // The same charge from the query string, as some frontends send it.
    app.post("/api/shopkit/billing/usage?description=2%20orders&amount=0.20").token(&token).await.assert_created();
    assert_eq!(fake.last_variables().unwrap()["price"]["amount"], "0.20");
    app.post("/api/shopkit/billing/usage?description=x").token(&token).await.assert_status(422);

    app.get("/api/shopkit/billing/subscribe?plan=Pro&replace=immediately").token(&token).await.assert_ok();
    assert_eq!(fake.last_variables().unwrap()["replacementBehavior"], "APPLY_IMMEDIATELY");

    // billing_on_install sends unpaid shops to the confirmation screen on page load.
    let app = Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_envs([
            ("APP_URL", "https://app.example"),
            ("DATABASE_URL", "sqlite::memory:"),
            ("SHOPIFY_API_KEY", CLIENT_ID),
            ("SHOPIFY_API_SECRET", CLIENT_SECRET),
            ("SHOPIFY_APP_URL", "https://app.example"),
            ("SHOPKIT_SHOP_BASE_OVERRIDE", fake.base_url().as_str()),
        ])
        .with_providers(|providers| {
            providers.add(
                ShopKitServiceProvider::new()
                    .plan(shopkit::BillingPlan::monthly("Pro", "9.99", "USD"))
                    .billing_on_install("Pro"),
            );
        })
        .with_routing(|routing, _| {
            routing.web(|route| {
                route.get("/", home);
            });
        })
        .refresh_database()
        .create();
    let token = app.scope(async || mint_session_token("new.myshopify.com", "1", now(), 60)).await;
    app.get(format!("/?embedded=1&shop=new.myshopify.com&id_token={token}"))
        .await
        .assert_ok()
        .assert_see("https://shop.example/confirm-charge")
        .assert_dont_see("Hello");
}

#[laravel::test]
async fn pos_tokens_are_staff_id_tokens() {
    let fake = FakeShopify::start().await;
    let app = configure(&fake, &[]).create();
    let (pos, checkout) = app
        .scope(async || {
            (
                mint_pos_token("store.myshopify.com", "1001", now(), 60),
                mint_extension_token("store.myshopify.com", None, now(), 300),
            )
        })
        .await;
    app.get("/api/pos-data").token(&pos).await.assert_ok().assert_see("store.myshopify.com staff=true user=1001");
    app.get("/api/pos-data").token(&checkout).await.assert_ok().assert_see("staff=false user=-");
    // A POS ID token also works on admin routes.
    app.get("/api/me").token(&pos).await.assert_ok();
}

#[laravel::test]
async fn undefined_tokens_get_a_clear_401() {
    let fake = FakeShopify::start().await;
    let app = configure(&fake, &[]).create();
    for token in ["undefined", "null"] {
        app.get("/api/pos-data")
            .header("authorization", format!("Bearer {token}"))
            .await
            .assert_unauthorized()
            .assert_see("getSessionToken() returns undefined");
        app.get("/api/me").header("authorization", format!("Bearer {token}")).await.assert_unauthorized();
    }
    assert_eq!(fake.exchanges(), 0);
}
