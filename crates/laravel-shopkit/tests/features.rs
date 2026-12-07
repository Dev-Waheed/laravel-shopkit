//! Tests for install routes, per-shop webhook registration, subscription sync, plan
//! gates and the legacy billing flow.

#![allow(clippy::unwrap_used, missing_docs)]

use std::sync::Mutex;

use laravel::db::{self, col};
use laravel::foundation::ApplicationBuilder;
use laravel::prelude::*;
use laravel::testing::prelude::*;
use serde_json::{Value, json};
use shopkit::{EmbeddedPage, ShopDomain, ShopKitServiceProvider, Subscribed};
use shopkit_testing::{
    CLIENT_ID, CLIENT_SECRET, FakeShopify, mint_session_token, signed_oauth_query, signed_webhook, signed_webhook_at,
};

static UNINSTALLED: Mutex<Vec<String>> = Mutex::new(Vec::new());

async fn home(page: EmbeddedPage) -> String {
    format!("Hello {}", page.shop.shop())
}

async fn shop_id(shop: shopkit::VerifiedShop) -> laravel::Result<String> {
    let response = shop.admin().graphql("{ shop { id } }").send().await?;
    Ok(response.data.to_string())
}

async fn reports(paid: Subscribed) -> String {
    format!("{} on {}", paid.shop.shop(), paid.subscription.name)
}

/// A fake Admin API that answers by operation.
fn shopify_api(shop: &str, body: &Value, active_plan: Option<&str>) -> Value {
    let query = body["query"].as_str().unwrap_or_default();
    let vars = &body["variables"];
    if query.contains("webhookSubscriptionCreate") {
        json!({ "webhookSubscriptionCreate": { "webhookSubscription": { "id": "gid://shopify/WebhookSubscription/1" }, "userErrors": [] } })
    } else if query.contains("currentAppInstallation") {
        let subs: Vec<Value> = active_plan
            .map(|name| json!({ "id": "gid://shopify/AppSubscription/1", "name": name, "status": "ACTIVE", "test": false }))
            .into_iter()
            .collect();
        json!({ "currentAppInstallation": { "activeSubscriptions": subs } })
    } else if query.contains("appSubscriptionCreate") {
        json!({ "appSubscriptionCreate": {
            "confirmationUrl": format!("https://{shop}/admin/charges/confirm?name={}", vars["name"].as_str().unwrap_or_default()),
            "appSubscription": { "id": "gid://shopify/AppSubscription/1" },
            "userErrors": []
        }})
    } else if query.contains("AppSubscription")
        && vars["id"] == "gid://shopify/AppSubscription/1"
        && shop == "cool.myshopify.com"
    {
        json!({ "node": { "id": "gid://shopify/AppSubscription/1", "name": "Pro", "status": "ACTIVE", "test": false } })
    } else {
        json!({ "node": null })
    }
}

fn configure(fake: &FakeShopify) -> ApplicationBuilder {
    let provider = ShopKitServiceProvider::new().register_webhooks(["orders/create"]).on_uninstall(async |event| {
        UNINSTALLED.lock().unwrap().push(event.shop.to_string());
        Ok(())
    });
    #[cfg(feature = "legacy-billing")]
    let provider = provider
        .discount_for(|shop, _plan| async move {
            (shop.as_str() == "vip.myshopify.com").then(|| shopkit::Discount::percent(50).for_intervals(3))
        })
        .plan(shopkit::BillingPlan::monthly("Pro", "9.99", "USD").trial_days(7))
        .plan(shopkit::BillingPlan::one_time("Setup", "49.00", "USD"));
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_envs([
            ("APP_URL", "https://app.example"),
            ("DATABASE_URL", "sqlite::memory:"),
            ("SHOPIFY_API_KEY", CLIENT_ID),
            ("SHOPIFY_API_SECRET", CLIENT_SECRET),
            ("SHOPIFY_APP_URL", "https://app.example"),
            ("SHOPIFY_APP_HANDLE", "my-app"),
            ("SHOPIFY_SCOPES", "read_products,write_products"),
            ("SHOPKIT_SHOP_BASE_OVERRIDE", fake.base_url().as_str()),
        ])
        .with_providers(move |providers| {
            providers.add(provider.clone());
        })
        .with_routing(|routing, _| {
            routing.web(|route| {
                route.get("/", home);
            });
            routing.api(|route| {
                route.get("/reports", reports);
                route.get("/shop-id", shop_id);
            });
        })
        .refresh_database()
}

fn now() -> i64 {
    laravel::now().timestamp().as_second()
}

fn send_webhook(app: &Application, topic: &str, shop: &str, id: &str, body: Value) -> laravel::testing::TestRequest {
    let (headers, body) = signed_webhook(topic, shop, id, &body);
    let mut request = app.post("/api/shopkit/webhooks").body(body);
    for (name, value) in headers {
        request = request.header(&name, value);
    }
    request
}

#[laravel::test]
async fn authorization_code_install_checks_state_and_signature() {
    const SHOP: &str = "oauth.myshopify.com";
    let fake = FakeShopify::start().await;
    let app = configure(&fake).create();

    let response = app.get(format!("/api/shopkit/auth?shop={SHOP}")).await;
    response.assert_status(302);
    let location = response.header("location").unwrap().to_owned();
    assert!(location.starts_with(&format!("https://{SHOP}/admin/oauth/authorize?client_id={CLIENT_ID}")), "{location}");
    assert!(location.contains("scope=read_products%2Cwrite_products"));
    assert!(location.contains("redirect_uri=https%3A%2F%2Fapp.example%2Fapi%2Fshopkit%2Fauth%2Fcallback"));
    let cookie = response.header("set-cookie").unwrap().to_owned();
    let state = cookie.split(';').next().unwrap().split_once('=').unwrap().1.to_owned();
    assert!(cookie.contains("HttpOnly") && cookie.contains("Secure"));

    let (good, wrong_state, stale) = app
        .scope(async || {
            (
                signed_oauth_query(SHOP, now(), &[("code", "abc"), ("state", &state)]),
                signed_oauth_query(SHOP, now(), &[("code", "abc"), ("state", "attacker")]),
                signed_oauth_query(SHOP, now() - 3600, &[("code", "abc"), ("state", &state)]),
            )
        })
        .await;
    let cookie_header = format!("shopkit_oauth_state={state}");

    app.get(format!("/api/shopkit/auth/callback?{good}")).await.assert_forbidden(); // no cookie
    app.get(format!("/api/shopkit/auth/callback?{wrong_state}"))
        .header("cookie", &cookie_header)
        .await
        .assert_forbidden();
    app.get(format!("/api/shopkit/auth/callback?{stale}")).header("cookie", &cookie_header).await.assert_unauthorized();
    let tampered = good.replace("code=abc", "code=xyz");
    app.get(format!("/api/shopkit/auth/callback?{tampered}"))
        .header("cookie", &cookie_header)
        .await
        .assert_unauthorized();
    assert_eq!(fake.exchanges(), 0);

    app.get(format!("/api/shopkit/auth/callback?{good}"))
        .header("cookie", &cookie_header)
        .await
        .assert_status(302)
        .assert_header("location", &format!("https://{SHOP}/admin/apps/{CLIENT_ID}"));
    assert_eq!(fake.exchanges(), 1);
    let shop = ShopDomain::parse(SHOP).unwrap();
    let status = app.scope(async || shopkit::shops::status(&shop).await.unwrap()).await;
    assert_eq!(status.as_deref(), Some("installed"));
    let expiring: Option<i64> = app
        .scope(async || {
            db::table("shopkit_offline_tokens")
                .filter(col("shop_domain").eq(SHOP))
                .value("access_expires_at")
                .await
                .unwrap()
        })
        .await;
    assert!(expiring.is_some(), "code installs also get expiring tokens");
}

#[laravel::test]
async fn install_route_rejects_bad_shops() {
    let fake = FakeShopify::start().await;
    let app = configure(&fake).create();
    app.get("/api/shopkit/auth?shop=evil.com").await.assert_bad_request();
    app.get("/api/shopkit/auth").await.assert_bad_request();
}

#[laravel::test]
async fn new_installs_are_subscribed_to_registered_topics() {
    const SHOP: &str = "hooks.myshopify.com";
    let fake = FakeShopify::start().await;
    fake.respond_with(|shop, body| shopify_api(shop, body, None));
    let app = configure(&fake).create();
    let token = app.scope(async || mint_session_token(SHOP, "1", now(), 60)).await;
    app.get(format!("/?embedded=1&shop={SHOP}&id_token={token}")).await.assert_ok();
    let variables = fake.last_variables().unwrap();
    assert_eq!(variables["topic"], "ORDERS_CREATE");
    assert_eq!(variables["sub"]["uri"], "https://app.example/api/shopkit/webhooks");
}

#[laravel::test]
async fn webhooks_follow_the_app_to_a_new_url() {
    const SHOP: &str = "moved.myshopify.com";
    static OLD_URL: Mutex<&str> = Mutex::new("https://old-tunnel.example/api/shopkit/webhooks");
    let fake = FakeShopify::start().await;
    let calls = std::sync::Arc::new(Mutex::new(Vec::<String>::new()));
    let seen = calls.clone();
    fake.respond_with(move |shop, body| {
        let query = body["query"].as_str().unwrap_or_default();
        if query.contains("webhookSubscriptions(") {
            seen.lock().unwrap().push("list".to_owned());
            return json!({ "webhookSubscriptions": {
                "nodes": [{ "id": "gid://shopify/WebhookSubscription/5", "topic": "ORDERS_CREATE", "uri": *OLD_URL.lock().unwrap() }],
                "pageInfo": { "hasNextPage": false },
            } });
        }
        if query.contains("webhookSubscriptionUpdate") {
            seen.lock().unwrap().push(format!("update {}", body["variables"]["sub"]["uri"].as_str().unwrap_or_default()));
            return json!({ "webhookSubscriptionUpdate": { "webhookSubscription": { "id": "gid://shopify/WebhookSubscription/5" }, "userErrors": [] } });
        }
        if query.contains("webhookSubscriptionCreate") {
            seen.lock().unwrap().push("create".to_owned());
        }
        shopify_api(shop, body, None)
    });
    let app = configure(&fake).create();
    let token = app.scope(async || mint_session_token(SHOP, "1", now(), 60)).await;
    let page = format!("/?embedded=1&shop={SHOP}&id_token={token}");

    // The install finds the subscription a dev tunnel left behind and moves it.
    app.get(&page).await.assert_ok();
    assert_eq!(*calls.lock().unwrap(), ["list", "update https://app.example/api/shopkit/webhooks"]);

    // Later page loads at the same URL ask Shopify nothing.
    calls.lock().unwrap().clear();
    *OLD_URL.lock().unwrap() = "https://app.example/api/shopkit/webhooks";
    app.get(&page).await.assert_ok();
    assert!(calls.lock().unwrap().is_empty(), "{:?}", calls.lock().unwrap());

    // The app was registered somewhere else (the tunnel changed under it): the next page
    // load syncs again.
    app.scope(async || {
        laravel::cache::put(
            "shopkit:webhook_url:moved.myshopify.com",
            "https://older.example/api/shopkit/webhooks",
            std::time::Duration::from_secs(60),
        )
        .await
        .unwrap()
    })
    .await;
    *OLD_URL.lock().unwrap() = "https://older.example/api/shopkit/webhooks";
    app.get(&page).await.assert_ok();
    assert_eq!(*calls.lock().unwrap(), ["list", "update https://app.example/api/shopkit/webhooks"]);
}

#[laravel::test]
async fn sync_webhooks_command_moves_every_installed_shop() {
    const SHOP: &str = "sync-all.myshopify.com";
    static REFUSE: Mutex<bool> = Mutex::new(false);
    let fake = FakeShopify::start().await;
    let calls = std::sync::Arc::new(Mutex::new(Vec::<String>::new()));
    let seen = calls.clone();
    fake.respond_with(move |shop, body| {
        let query = body["query"].as_str().unwrap_or_default();
        if query.contains("webhookSubscriptions(") {
            seen.lock().unwrap().push("list".to_owned());
            return json!({ "webhookSubscriptions": {
                "nodes": [{ "id": "gid://shopify/WebhookSubscription/5", "topic": "ORDERS_CREATE", "uri": "https://old.example/api/shopkit/webhooks" }],
                "pageInfo": { "hasNextPage": false },
            } });
        }
        if query.contains("webhookSubscriptionUpdate") {
            seen.lock().unwrap().push("update".to_owned());
            let errors = if *REFUSE.lock().unwrap() { json!([{ "field": ["uri"], "message": "Address is invalid" }]) } else { json!([]) };
            return json!({ "webhookSubscriptionUpdate": { "webhookSubscription": { "id": "gid://shopify/WebhookSubscription/5" }, "userErrors": errors } });
        }
        shopify_api(shop, body, None)
    });
    let app = configure(&fake).create();
    let token = app.scope(async || mint_session_token(SHOP, "1", now(), 60)).await;
    app.get(format!("/?embedded=1&shop={SHOP}&id_token={token}")).await.assert_ok();

    // Synced now, even though the cache says the shop is already at this URL.
    calls.lock().unwrap().clear();
    app.command("shopkit:sync-webhooks")
        .await
        .assert_successful()
        .assert_output_contains("Webhook URL: https://app.example/api/shopkit/webhooks")
        .assert_output_contains(&format!("synced {SHOP}"));
    assert_eq!(*calls.lock().unwrap(), ["list", "update"]);

    app.command("shopkit:sync-webhooks --shop other.myshopify.com")
        .await
        .assert_successful()
        .assert_error_output_contains("No installed shops.");

    // A shop Shopify refuses fails the run.
    *REFUSE.lock().unwrap() = true;
    app.command(&format!("shopkit:sync-webhooks --shop {SHOP}")).await.assert_failed();
    *REFUSE.lock().unwrap() = false;

    // --queue leaves the work to the worker.
    let queue = app.scope(async || laravel::queue::fake()).await;
    app.command("shopkit:sync-webhooks --queue")
        .await
        .assert_successful()
        .assert_output_contains(&format!("queued {SHOP}"));
    queue.assert_pushed_where::<shopkit::jobs::SyncWebhooks>(|job| job.shop == SHOP);
}

#[laravel::test]
async fn subscription_and_scope_webhooks_are_synced() {
    const SHOP: &str = "sync.myshopify.com";
    let fake = FakeShopify::start().await;
    fake.respond_with(|shop, body| shopify_api(shop, body, None));
    let app = configure(&fake).create();
    let token = app.scope(async || mint_session_token(SHOP, "1", now(), 60)).await;
    app.get(format!("/?embedded=1&shop={SHOP}&id_token={token}")).await.assert_ok();

    send_webhook(
        &app,
        "app_subscriptions/update",
        SHOP,
        "wh-sub-1",
        json!({ "app_subscription": { "admin_graphql_api_id": "gid://shopify/AppSubscription/77", "name": "Pro", "status": "active" } }),
    )
    .await
    .assert_ok();
    send_webhook(
        &app,
        "app/scopes_update",
        SHOP,
        "wh-scopes-1",
        json!({ "current": ["read_orders", "read_products"] }),
    )
    .await
    .assert_ok();

    let shop = ShopDomain::parse(SHOP).unwrap();
    let (plan, scopes) = app
        .scope(async || {
            let plan = shopkit::shops::active_plan(&shop).await.unwrap();
            let scopes: Option<String> =
                db::table("shopkit_offline_tokens").filter(col("shop_domain").eq(SHOP)).value("scopes").await.unwrap();
            (plan, scopes)
        })
        .await;
    assert_eq!(plan.as_deref(), Some("Pro"));
    assert_eq!(scopes.as_deref(), Some("read_orders,read_products"));

    // A later cancellation updates the same row.
    send_webhook(
        &app,
        "app_subscriptions/update",
        SHOP,
        "wh-sub-2",
        json!({ "app_subscription": { "admin_graphql_api_id": "gid://shopify/AppSubscription/77", "name": "Pro", "status": "cancelled" } }),
    )
    .await
    .assert_ok();
    let plan = app.scope(async || shopkit::shops::active_plan(&shop).await.unwrap()).await;
    assert_eq!(plan, None);
}

#[laravel::test]
async fn uninstall_hook_runs_after_tokens_are_deleted() {
    const SHOP: &str = "bye.myshopify.com";
    let fake = FakeShopify::start().await;
    fake.respond_with(|shop, body| shopify_api(shop, body, None));
    let app = configure(&fake).create();
    let token = app.scope(async || mint_session_token(SHOP, "1", now(), 60)).await;
    app.get(format!("/?embedded=1&shop={SHOP}&id_token={token}")).await.assert_ok();
    send_webhook(&app, "app/uninstalled", SHOP, "wh-bye", json!({})).await.assert_ok();
    assert!(UNINSTALLED.lock().unwrap().iter().any(|s| s == SHOP));
    let installed = app.scope(async || shopkit::shops::installed().await.unwrap()).await;
    assert!(!installed.iter().any(|s| s.as_str() == SHOP));
}

#[laravel::test]
async fn subscribed_routes_need_an_active_plan() {
    let fake = FakeShopify::start().await;
    fake.respond_with(|shop, body| shopify_api(shop, body, None));
    let app = configure(&fake).create();
    let token = app.scope(async || mint_session_token("free.myshopify.com", "1", now(), 60)).await;
    let response = app.get("/api/reports").token(&token).await;
    response
        .assert_status(402)
        .assert_header("x-shopkit-plan-url", "https://admin.shopify.com/store/free/charges/my-app/pricing_plans");

    let fake = FakeShopify::start().await;
    fake.respond_with(|shop, body| shopify_api(shop, body, Some("Pro")));
    let app = configure(&fake).create();
    let token = app.scope(async || mint_session_token("paid.myshopify.com", "1", now(), 60)).await;
    app.get("/api/reports").token(&token).await.assert_ok().assert_see("paid.myshopify.com on Pro");
}

#[cfg(feature = "legacy-billing")]
#[laravel::test]
async fn legacy_billing_flow_verifies_shop_and_plan() {
    use shopkit::core::billing::sign_return_state;
    use shopkit::core::secret::Secret;

    const SHOP: &str = "cool.myshopify.com";
    let fake = FakeShopify::start().await;
    fake.respond_with(|shop, body| shopify_api(shop, body, None));
    let app = configure(&fake).create();
    let token = app.scope(async || mint_session_token(SHOP, "1", now(), 60)).await;

    let response = app.get("/api/shopkit/billing/subscribe?plan=pro").token(&token).await;
    response.assert_ok();
    let url = response.json()["confirmation_url"].as_str().unwrap().to_owned();
    assert!(url.starts_with(&format!("https://{SHOP}/admin/charges/confirm")));
    let return_url = fake.last_variables().unwrap()["returnUrl"].as_str().unwrap().to_owned();
    assert!(return_url.starts_with("https://app.example/api/shopkit/billing/return?state="));
    app.get("/api/shopkit/billing/subscribe?plan=nope").token(&token).await.assert_not_found();

    let secret = Secret::new(CLIENT_SECRET);
    let shop = ShopDomain::parse(SHOP).unwrap();
    let (state, forged) = app
        .scope(async || {
            (
                sign_return_state(&secret, &shop, "Pro", now() + 600),
                sign_return_state(&Secret::new("attacker"), &shop, "Pro", now() + 600),
            )
        })
        .await;
    let encode = |s: &str| url::form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>();

    // T4: a forged state, or no state, changes nothing.
    app.get(format!("/api/shopkit/billing/return?state={}&charge_id=1", encode(&forged))).await.assert_forbidden();
    app.get("/api/shopkit/billing/return?charge_id=1&shop=cool.myshopify.com").await.assert_forbidden();

    // A charge ID that this shop's token cannot see is not recorded.
    app.get(format!("/api/shopkit/billing/return?state={}&charge_id=2", encode(&state))).await.assert_status(302);
    let charges = app.scope(async || shopkit::shops::charges(&shop).await.unwrap()).await;
    assert!(charges.is_empty());

    // The real charge is verified and recorded.
    app.get(format!("/api/shopkit/billing/return?state={}&charge_id=1", encode(&state)))
        .await
        .assert_status(302)
        .assert_header("location", &format!("https://{SHOP}/admin/apps/{CLIENT_ID}"));
    let plan = app.scope(async || shopkit::shops::active_plan(&shop).await.unwrap()).await;
    assert_eq!(plan.as_deref(), Some("Pro"));
}

fn uninstall_count(shop: &str) -> usize {
    UNINSTALLED.lock().unwrap().iter().filter(|s| s.as_str() == shop).count()
}

#[laravel::test]
async fn repeated_uninstall_deliveries_run_the_hook_once() {
    const SHOP: &str = "twice.myshopify.com";
    let fake = FakeShopify::start().await;
    fake.respond_with(|shop, body| shopify_api(shop, body, None));
    let app = configure(&fake).create();
    let token = app.scope(async || mint_session_token(SHOP, "1", now(), 60)).await;
    app.get(format!("/?embedded=1&shop={SHOP}&id_token={token}")).await.assert_ok();

    // Shopify can send the same uninstall twice, with different webhook IDs.
    send_webhook(&app, "app/uninstalled", SHOP, "wh-twice-1", json!({})).await.assert_ok();
    send_webhook(&app, "app/uninstalled", SHOP, "wh-twice-2", json!({})).await.assert_ok();
    send_webhook(&app, "app/uninstalled", SHOP, "wh-twice-1", json!({})).await.assert_ok();
    assert_eq!(uninstall_count(SHOP), 1);
    let shop = ShopDomain::parse(SHOP).unwrap();
    let status = app.scope(async || shopkit::shops::status(&shop).await.unwrap()).await;
    assert_eq!(status.as_deref(), Some("uninstalled"));

    // A reinstall followed by a new uninstall runs the hook again.
    let token = app.scope(async || mint_session_token(SHOP, "1", now(), 60)).await;
    app.get(format!("/?embedded=1&shop={SHOP}&id_token={token}")).await.assert_ok();
    send_webhook(&app, "app/uninstalled", SHOP, "wh-twice-3", json!({})).await.assert_ok();
    assert_eq!(uninstall_count(SHOP), 2);
}

#[laravel::test]
async fn uninstall_sent_before_a_reinstall_keeps_the_new_tokens() {
    const SHOP: &str = "late.myshopify.com";
    let fake = FakeShopify::start().await;
    fake.respond_with(|shop, body| shopify_api(shop, body, None));
    let app = configure(&fake).create();
    let token = app.scope(async || mint_session_token(SHOP, "1", now(), 60)).await;
    app.get(format!("/?embedded=1&shop={SHOP}&id_token={token}")).await.assert_ok();

    // Triggered an hour before this install, delivered now (a Shopify retry).
    let triggered = app.scope(async || now() - 3600).await;
    let (headers, body) = signed_webhook_at("app/uninstalled", SHOP, "wh-late", &json!({}), triggered);
    let mut request = app.post("/api/shopkit/webhooks").body(body);
    for (name, value) in headers {
        request = request.header(&name, value);
    }
    request.await.assert_ok();

    assert_eq!(uninstall_count(SHOP), 0);
    let shop = ShopDomain::parse(SHOP).unwrap();
    let status = app.scope(async || shopkit::shops::status(&shop).await.unwrap()).await;
    assert_eq!(status.as_deref(), Some("installed"));
    let installed = app.scope(async || shopkit::shops::installed().await.unwrap()).await;
    assert!(installed.iter().any(|s| s.as_str() == SHOP), "tokens were kept");
}

#[laravel::test]
async fn frozen_subscription_is_not_sent_to_pick_a_plan() {
    let fake = FakeShopify::start().await;
    fake.respond_with(|_, body| {
        if body["query"].as_str().unwrap_or_default().contains("currentAppInstallation") {
            json!({ "currentAppInstallation": { "activeSubscriptions": [
                { "id": "gid://shopify/AppSubscription/9", "name": "Pro", "status": "FROZEN", "test": false }
            ] } })
        } else {
            json!({})
        }
    });
    let app = configure(&fake).create();
    let token = app.scope(async || mint_session_token("frozen.myshopify.com", "1", now(), 60)).await;
    let response = app.get("/api/reports").token(&token).await;
    response.assert_status(402);
    assert!(response.header("x-shopkit-plan-url").is_none(), "no second subscription offered");
    assert_eq!(response.json()["status"], "frozen");
}

#[laravel::test]
async fn embedded_page_accepts_extra_query_parameters() {
    const SHOP: &str = "paged.myshopify.com";
    let fake = FakeShopify::start().await;
    fake.respond_with(|shop, body| shopify_api(shop, body, None));
    let app = configure(&fake).create();
    let token = app.scope(async || mint_session_token(SHOP, "1", now(), 60)).await;
    // The admin keeps the app's own query string (pagination, filters) next to the
    // signed parameters; the page is verified from the session token, not the query.
    app.get(format!("/?embedded=1&shop={SHOP}&host=YWRtaW4&id_token={token}&page=2&sort=name&hmac=stale&timestamp=1"))
        .await
        .assert_ok()
        .assert_see(SHOP);
}

#[cfg(feature = "legacy-billing")]
#[laravel::test]
async fn discount_lookup_applies_to_chosen_shops_only() {
    let fake = FakeShopify::start().await;
    fake.respond_with(|shop, body| shopify_api(shop, body, None));
    let app = configure(&fake).create();

    let vip = app.scope(async || mint_session_token("vip.myshopify.com", "1", now(), 60)).await;
    app.get("/api/shopkit/billing/subscribe?plan=pro").token(&vip).await.assert_ok();
    let vars = fake.last_variables().unwrap();
    let discount = &vars["lineItems"][0]["plan"]["appRecurringPricingDetails"]["discount"];
    assert_eq!(discount["value"]["percentage"], json!(0.5));
    assert_eq!(discount["durationLimitInIntervals"], json!(3));

    let other = app.scope(async || mint_session_token("cool.myshopify.com", "1", now(), 60)).await;
    app.get("/api/shopkit/billing/subscribe?plan=pro").token(&other).await.assert_ok();
    let vars = fake.last_variables().unwrap();
    assert!(vars["lineItems"][0]["plan"]["appRecurringPricingDetails"].get("discount").is_none());
}

fn test_subscription_api(store_plan: &'static str) -> impl Fn(&str, &Value) -> Value + Send + Sync + 'static {
    move |_, body| {
        let query = body["query"].as_str().unwrap_or_default();
        if query.contains("ShopKitShopPlan") {
            json!({ "shop": { "plan": { "publicDisplayName": store_plan, "partnerDevelopment": false, "shopifyPlus": false } } })
        } else if query.contains("currentAppInstallation") {
            json!({ "currentAppInstallation": { "activeSubscriptions": [
                { "id": "gid://shopify/AppSubscription/5", "name": "Pro", "status": "ACTIVE", "test": true }
            ] } })
        } else {
            json!({})
        }
    }
}

#[laravel::test]
async fn shopify_forced_test_charges_pass_on_staff_stores_only() {
    // Shopify's app reviewers use staff stores, where every charge is a test charge.
    let fake = FakeShopify::start().await;
    fake.respond_with(test_subscription_api("Staff"));
    let app = configure(&fake).create();
    let token = app.scope(async || mint_session_token("review.myshopify.com", "1", now(), 60)).await;
    app.get("/api/reports").token(&token).await.assert_ok().assert_see("on Pro");

    // On a paying store a test charge still does not unlock the app.
    let fake = FakeShopify::start().await;
    fake.respond_with(test_subscription_api("Basic"));
    let app = configure(&fake).create();
    let token = app.scope(async || mint_session_token("real.myshopify.com", "1", now(), 60)).await;
    app.get("/api/reports").token(&token).await.assert_status(402);
}

#[cfg(feature = "legacy-billing")]
#[laravel::test]
async fn reinstalling_does_not_start_a_new_trial() {
    use shopkit::core::billing::sign_return_state;
    use shopkit::core::secret::Secret;

    const SHOP: &str = "trial.myshopify.com";
    let fake = FakeShopify::start().await;
    fake.respond_with(|shop, body| {
        let query = body["query"].as_str().unwrap_or_default();
        if query.contains("node(id") {
            json!({ "node": { "id": "gid://shopify/AppSubscription/1", "name": "Pro", "status": "ACTIVE", "test": false, "trialDays": 7 } })
        } else {
            shopify_api(shop, body, None)
        }
    });
    let app = configure(&fake).create();
    let shop = ShopDomain::parse(SHOP).unwrap();
    let token = app.scope(async || mint_session_token(SHOP, "1", now(), 60)).await;
    app.get(format!("/?embedded=1&shop={SHOP}&id_token={token}")).await.assert_ok();

    app.get("/api/shopkit/billing/subscribe?plan=pro").token(&token).await.assert_ok();
    assert_eq!(fake.last_variables().unwrap()["trialDays"], 7, "first subscription: full trial");
    let state = app.scope(async || sign_return_state(&Secret::new(CLIENT_SECRET), &shop, "Pro", now() + 600)).await;
    let encoded = url::form_urlencoded::byte_serialize(state.as_bytes()).collect::<String>();
    app.get(format!("/api/shopkit/billing/return?state={encoded}&charge_id=1")).await.assert_status(302);

    // Uninstall and come back three days later.
    send_webhook(&app, "app/uninstalled", SHOP, "wh-trial-bye", json!({})).await.assert_ok();
    app.travel(std::time::Duration::from_secs(3 * 86_400));
    let token = app.scope(async || mint_session_token(SHOP, "1", now(), 60)).await;
    app.get(format!("/?embedded=1&shop={SHOP}&id_token={token}")).await.assert_ok();
    app.get("/api/shopkit/billing/subscribe?plan=pro").token(&token).await.assert_ok();
    assert_eq!(fake.last_variables().unwrap()["trialDays"], 3, "7 days minus 4 used (the start day counts)");

    app.scope(async || shopkit::shops::reset_trial(&shop).await.unwrap()).await;
    app.get("/api/shopkit/billing/subscribe?plan=pro").token(&token).await.assert_ok();
    assert_eq!(fake.last_variables().unwrap()["trialDays"], 7, "reset_trial gives a fresh trial");
}

#[laravel::test]
async fn application_only_tokens_keep_a_shop_working_without_a_refresh_token() {
    const SHOP: &str = "orphan.myshopify.com";
    let fake = FakeShopify::start().await;
    fake.respond_with(|shop, body| shopify_api(shop, body, Some("Pro")));
    let key = shopkit::core::app_only::AppKey::generate("test-key").unwrap();
    fake.register_app_key(&key.public_jwk());
    let pem = key.to_pem().replace('\n', "\\n");
    let app = configure(&fake)
        .with_envs([("SHOPIFY_APP_KEY_ID", "test-key".to_owned()), ("SHOPIFY_APP_PRIVATE_KEY", pem)])
        .create();
    let token = app.scope(async || mint_session_token(SHOP, "1", now(), 60)).await;
    app.get(format!("/?embedded=1&shop={SHOP}&id_token={token}")).await.assert_ok();

    // Two hours later the access token has expired and the refresh token is gone.
    fake.revoke_refresh_token(SHOP);
    app.travel(std::time::Duration::from_secs(2 * 3600));
    let shop = ShopDomain::parse(SHOP).unwrap();
    let plan = app
        .scope(async || {
            let shopkit = laravel::resolve::<shopkit::ShopKit>().await.unwrap();
            shopkit::core::billing::active_subscriptions(&shopkit.admin_for_installed(&shop)).await.unwrap()
        })
        .await;
    assert_eq!(plan[0].name, "Pro");
    assert_eq!(fake.app_only_issued(), 1);
}

#[laravel::test]
async fn question_mark_on_a_shopify_error_answers_bad_gateway() {
    const SHOP: &str = "gateway.myshopify.com";
    let fake = FakeShopify::start().await;
    fake.respond_with(|_, _| json!({ "shop": { "id": "gid://shopify/Shop/1" } }));
    let app = configure(&fake).create();
    let token = app.scope(async || mint_session_token(SHOP, "1", now(), 60)).await;
    app.get("/api/shop-id").token(&token).await.assert_ok().assert_see("gid://shopify/Shop/1");
    fake.revoke_access_token(SHOP);
    fake.revoke_refresh_token(SHOP);
    app.get("/api/shop-id").token(&token).await.assert_status(502);
}
