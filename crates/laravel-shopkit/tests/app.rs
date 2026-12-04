//! End-to-end tests: a Laravel Rust app with ShopKit installed, talking to a fake
//! Shopify. Threat IDs (T1–T12) refer to `spec/SPEC.md`, section 10.

#![allow(clippy::unwrap_used, missing_docs)]

use std::sync::atomic::{AtomicUsize, Ordering};

use laravel::db::{self, col};
use laravel::foundation::ApplicationBuilder;
use laravel::prelude::*;
use laravel::testing::prelude::*;
use serde_json::{Value, json};
use shopkit::{AppProxy, EmbeddedPage, ShopKitServiceProvider, VerifiedShop};
use shopkit_testing::{CLIENT_ID, CLIENT_SECRET, FakeShopify, mint_session_token, signed_proxy_query, signed_webhook};

const SHOP: &str = "cool.myshopify.com";

static ORDERS: AtomicUsize = AtomicUsize::new(0);
static INSTALLS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

async fn products(shop: VerifiedShop) -> laravel::Result<Json<Value>> {
    let response = shop
        .admin()
        .graphql("{ shop { myshopifyDomain } }")
        .send()
        .await
        .map_err(|e| laravel::abort_with(502, e.to_string()))?;
    Ok(Json(json!({ "shop": shop.shop().as_str(), "data": response.data, "user": shop.user_id() })))
}

async fn home(page: EmbeddedPage) -> String {
    format!("Hello {}", page.shop.shop())
}

async fn proxy(request: AppProxy) -> String {
    format!("proxy for {} customer {:?}", request.shop, request.logged_in_customer_id)
}

fn configure(fake: &FakeShopify) -> ApplicationBuilder {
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
        .with_providers(|providers| {
            providers.add(
                ShopKitServiceProvider::new()
                    .on_webhook("orders/create", async |event| {
                        assert_eq!(event.shop.as_str(), SHOP);
                        ORDERS.fetch_add(1, Ordering::SeqCst);
                        Ok(())
                    })
                    .on_install(async |event| {
                        INSTALLS.lock().unwrap().push(event.shop.to_string());
                        Ok(())
                    }),
            );
        })
        .with_routing(|routing, _| {
            routing.web(|route| {
                route.get("/", home);
                route.get("/apps/proxy", proxy);
            });
            routing.api(|route| {
                route.get("/products", products);
                route.post("/products", products);
                route.get("/authenticate", products);
            });
        })
        .refresh_database()
}

fn now() -> i64 {
    laravel::now().timestamp().as_second()
}

#[laravel::test]
async fn requests_without_a_session_token_get_401_with_the_retry_header() {
    let fake = FakeShopify::start().await;
    let app = configure(&fake).create();
    app.get("/api/products").await.assert_unauthorized().assert_header("x-shopify-retry-invalid-session-request", "1");
}

#[laravel::test]
async fn a_valid_session_token_installs_the_shop_and_calls_the_api() {
    let fake = FakeShopify::start().await;
    let app = configure(&fake).create();
    const SHOP: &str = "installer.myshopify.com";
    let token = app.scope(async || mint_session_token(SHOP, "42", now(), 60)).await;

    let response = app.get("/api/products").token(&token).await;
    response.assert_ok();
    let body = response.json();
    assert_eq!(body["shop"], SHOP);
    assert_eq!(body["user"], "42");
    assert_eq!(body["data"]["shop"]["myshopifyDomain"], SHOP);
    assert_eq!(fake.exchanges(), 1);

    // POST with a bearer token works too, and the token is reused.
    app.post("/api/products").token(&token).await.assert_ok();
    assert_eq!(fake.exchanges(), 1);
    let installs = INSTALLS.lock().unwrap().iter().filter(|s| *s == SHOP).count();
    assert_eq!(installs, 1, "the install hook runs once");

    let status: Option<String> = app
        .scope(async || db::table("shopkit_shops").filter(col("domain").eq(SHOP)).value("status").await.unwrap())
        .await;
    assert_eq!(status.as_deref(), Some("installed"));

    // Tokens are encrypted at rest.
    let stored: Option<String> = app
        .scope(async || {
            db::table("shopkit_offline_tokens").filter(col("shop_domain").eq(SHOP)).value("access_token").await.unwrap()
        })
        .await;
    let stored = stored.unwrap();
    assert!(!stored.contains("shpat_"), "token stored in plain text");
}

#[laravel::test]
async fn t1_a_token_for_one_shop_cannot_name_another() {
    let fake = FakeShopify::start().await;
    let app = configure(&fake).create();
    let token = app.scope(async || mint_session_token(SHOP, "42", now(), 60)).await;

    app.get("/api/products?shop=other.myshopify.com").token(&token).await.assert_forbidden();
    app.get("/api/products").token(&token).header("x-shop-domain", "other.myshopify.com").await.assert_forbidden();
    app.get("/api/products?shop=not-a-shop").token(&token).await.assert_forbidden();
    // Naming the same shop is fine.
    app.get(format!("/api/products?shop={SHOP}")).token(&token).await.assert_ok();
}

#[laravel::test]
async fn t2_t3_paths_and_shop_names_never_bypass_authentication() {
    let fake = FakeShopify::start().await;
    let app = configure(&fake).create();
    app.get("/api/products?x=/authenticate").await.assert_unauthorized();
    app.get("/api/products?return=/billing").await.assert_unauthorized();
    app.get("/api/authenticate").await.assert_unauthorized();
    app.get(format!("/api/products?shop={SHOP}")).await.assert_unauthorized();
    assert_eq!(fake.exchanges(), 0);
}

#[laravel::test]
async fn t7_forged_and_expired_tokens_are_refused() {
    let fake = FakeShopify::start().await;
    let app = configure(&fake).create();
    let (forged, expired, wrong_app) = app
        .scope(async || {
            (
                shopkit_testing::mint_session_token_with(CLIENT_ID, "wrong-secret", SHOP, "42", now(), 60),
                mint_session_token(SHOP, "42", now() - 120, 60),
                shopkit_testing::mint_session_token_with("another-app", CLIENT_SECRET, SHOP, "42", now(), 60),
            )
        })
        .await;
    for token in [forged, expired, wrong_app] {
        app.get("/api/products").token(&token).await.assert_unauthorized();
    }
    // `id_token` in the query is only accepted on GET.
    let token = app.scope(async || mint_session_token(SHOP, "42", now(), 60)).await;
    app.post(format!("/api/products?id_token={token}")).await.assert_unauthorized();
    assert_eq!(fake.exchanges(), 0);
}

#[laravel::test]
async fn embedded_page_loads_bounce_and_frame() {
    let fake = FakeShopify::start().await;
    let app = configure(&fake).create();

    // No id_token: go to the bounce page, which reloads this URL.
    let response = app.get(format!("/?embedded=1&shop={SHOP}&host=abc")).await;
    response.assert_status(302);
    let location = response.header("location").unwrap().to_owned();
    assert!(location.starts_with("/shopkit/session-token?"), "{location}");
    assert!(location.contains("shopify-reload=https%3A%2F%2Fapp.example%2F%3Fembedded%3D1"), "{location}");

    // The bounce page renders App Bridge with the API key, for same-origin reloads only.
    app.get(&location).await.assert_ok().assert_see(CLIENT_ID).assert_see("app-bridge.js");
    app.get("/shopkit/session-token?shopify-reload=https%3A%2F%2Fevil.example%2F").await.assert_bad_request();

    // With a fresh id_token the page renders, with a frame-ancestors policy.
    let token = app.scope(async || mint_session_token(SHOP, "42", now(), 60)).await;
    app.get(format!("/?embedded=1&shop={SHOP}&host=abc&id_token={token}"))
        .await
        .assert_ok()
        .assert_see(&format!("Hello {SHOP}"))
        .assert_header(
            "content-security-policy",
            &format!("frame-ancestors https://{SHOP} https://admin.shopify.com;"),
        );

    // Opened outside the admin: sent into the shop's admin.
    app.get(format!("/?shop={SHOP}")).await.assert_ok().assert_see(&format!("https://{SHOP}/admin/apps/{CLIENT_ID}"));
}

#[laravel::test]
async fn t8_t9_webhooks_are_verified_deduplicated_and_queued() {
    let fake = FakeShopify::start().await;
    let app = configure(&fake).create();
    let before = ORDERS.load(Ordering::SeqCst);
    let (headers, body) = signed_webhook("orders/create", SHOP, "wh-t9", &json!({ "id": 7 }));

    let send = |headers: Vec<(String, String)>, body: Vec<u8>| {
        let mut request = app.post("/api/shopkit/webhooks").body(body);
        for (name, value) in headers {
            request = request.header(&name, value);
        }
        request
    };

    send(headers.clone(), body.clone()).await.assert_ok();
    send(headers.clone(), body.clone()).await.assert_ok();
    assert_eq!(ORDERS.load(Ordering::SeqCst), before + 1, "duplicate delivery processed once");

    let status: Option<String> = app
        .scope(async || {
            db::table("shopkit_webhook_receipts").filter(col("webhook_id").eq("wh-t9")).value("status").await.unwrap()
        })
        .await;
    assert_eq!(status.as_deref(), Some("processed"));

    // T8: a changed body fails the HMAC.
    let mut tampered = body.clone();
    tampered.push(b' ');
    send(headers.clone(), tampered).await.assert_unauthorized();

    // Unsigned.
    let unsigned: Vec<_> = headers.into_iter().filter(|(k, _)| k != "X-Shopify-Hmac-Sha256").collect();
    send(unsigned, body).await.assert_unauthorized();
}

#[laravel::test]
async fn app_uninstalled_forgets_tokens_and_reinstall_works() {
    let fake = FakeShopify::start().await;
    let app = configure(&fake).create();
    let token = app.scope(async || mint_session_token(SHOP, "42", now(), 60)).await;
    app.get("/api/products").token(&token).await.assert_ok();

    let (headers, body) = signed_webhook("app/uninstalled", SHOP, "wh-uninstall", &json!({ "id": 1 }));
    let mut request = app.post("/api/shopkit/webhooks").body(body);
    for (name, value) in headers {
        request = request.header(&name, value);
    }
    request.await.assert_ok();

    let tokens = app
        .scope(async || db::table("shopkit_offline_tokens").filter(col("shop_domain").eq(SHOP)).count().await.unwrap())
        .await;
    assert_eq!(tokens, 0);
    let status: Option<String> = app
        .scope(async || db::table("shopkit_shops").filter(col("domain").eq(SHOP)).value("status").await.unwrap())
        .await;
    assert_eq!(status.as_deref(), Some("uninstalled"));

    // Reinstall: the next load exchanges again.
    app.get("/api/products").token(&token).await.assert_ok();
    assert_eq!(fake.exchanges(), 2);
}

#[laravel::test]
async fn t10_app_proxy_requests_are_signed_and_fresh() {
    let fake = FakeShopify::start().await;
    let app = configure(&fake).create();
    let (fresh, stale) = app
        .scope(async || {
            (
                signed_proxy_query(SHOP, now(), &[("logged_in_customer_id", "99")]),
                signed_proxy_query(SHOP, now() - 3600, &[]),
            )
        })
        .await;
    app.get(format!("/apps/proxy?{fresh}")).await.assert_ok().assert_see("customer Some(\"99\")");
    app.get(format!("/apps/proxy?{stale}")).await.assert_unauthorized();
    app.get(format!("/apps/proxy?{}", fresh.replace("cool.myshopify.com", "evil.myshopify.com")))
        .await
        .assert_unauthorized();
}

#[laravel::test]
async fn doctor_prints_the_toml_snippet() {
    let fake = FakeShopify::start().await;
    let app = configure(&fake).create();
    app.command("shopkit:doctor")
        .await
        .assert_output_contains("https://app.example/api/shopkit/webhooks")
        .assert_output_contains("compliance_topics");
}
