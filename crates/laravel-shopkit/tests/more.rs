//! Tests for custom-app mode, login page and hooks, free access, script tags and the
//! token commands.

#![allow(clippy::unwrap_used, missing_docs)]

use std::sync::Mutex;

use laravel::foundation::ApplicationBuilder;
use laravel::prelude::*;
use laravel::testing::prelude::*;
use serde_json::{Value, json};
use shopkit::{EmbeddedPage, ShopDomain, ShopKit, ShopKitServiceProvider, SingleStore, Subscribed};
use shopkit_testing::{CLIENT_ID, CLIENT_SECRET, FakeShopify, mint_session_token, signed_webhook};

static LOGINS: Mutex<Vec<String>> = Mutex::new(Vec::new());
static PLAN_CHANGES: Mutex<Vec<(String, String, String)>> = Mutex::new(Vec::new());

async fn home(page: EmbeddedPage) -> String {
    format!("Hello {}", page.shop.shop())
}

async fn reports(paid: Subscribed) -> String {
    paid.subscription.name
}

async fn store_name(SingleStore(admin): SingleStore) -> laravel::Result<String> {
    let shop = admin.rest().shop().await.map_err(|e| laravel::abort_with(502, e.to_string()))?;
    Ok(shop["name"].as_str().unwrap_or_default().to_owned())
}

fn api(body: &Value, dev_store: bool) -> Value {
    let query = body["query"].as_str().unwrap_or_default();
    if query.contains("ShopKitShopPlan") {
        let name = if dev_store { "Development" } else { "Basic" };
        json!({ "shop": { "plan": { "publicDisplayName": name, "partnerDevelopment": dev_store, "shopifyPlus": false } } })
    } else if query.contains("currentAppInstallation") {
        json!({ "currentAppInstallation": { "activeSubscriptions": [] } })
    } else if query.contains("scriptTagCreate") {
        json!({ "scriptTagCreate": { "scriptTag": { "id": "gid://shopify/ScriptTag/1" }, "userErrors": [] } })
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
        ("SHOPIFY_SCOPES", "read_products"),
        ("SHOPKIT_SHOP_BASE_OVERRIDE", fake.base_url().as_str()),
    ]
    .iter()
    .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
    .collect();
    envs.extend(extra.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())));
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_envs(envs)
        .with_providers(|providers| {
            providers.add(
                ShopKitServiceProvider::new()
                    .register_script_tags(["https://cdn.example/widget.js"])
                    .on_login(async |event| {
                        LOGINS.lock().unwrap().push(event.shop.to_string());
                        Ok(())
                    })
                    .on_plan_change(async |event| {
                        PLAN_CHANGES.lock().unwrap().push((event.shop.to_string(), event.plan, event.status));
                        Ok(())
                    }),
            );
        })
        .with_routing(|routing, _| {
            routing.web(|route| {
                route.get("/", home);
            });
            routing.api(|route| {
                route.get("/reports", reports);
                route.get("/store-name", store_name);
            });
        })
        .refresh_database()
}

fn now() -> i64 {
    laravel::now().timestamp().as_second()
}

#[laravel::test]
async fn opening_the_app_with_no_shop_shows_the_install_page() {
    let fake = FakeShopify::start().await;
    let app = configure(&fake, &[]).create();
    app.get("/").await.assert_ok().assert_see("Store domain").assert_see("/api/shopkit/auth");
}

#[laravel::test]
async fn login_hook_runs_and_script_tags_are_added_on_install() {
    const SHOP: &str = "login.myshopify.com";
    let fake = FakeShopify::start().await;
    fake.respond_with(|_, body| api(body, false));
    let app = configure(&fake, &[]).create();
    let token = app.scope(async || mint_session_token(SHOP, "1", now(), 60)).await;
    app.get(format!("/?embedded=1&shop={SHOP}&id_token={token}")).await.assert_ok();
    assert!(LOGINS.lock().unwrap().iter().any(|s| s == SHOP));
    let vars = fake.last_variables().unwrap();
    assert_eq!(vars["input"]["src"], "https://cdn.example/widget.js");
}

#[laravel::test]
async fn plan_change_hook_runs_on_subscription_webhooks() {
    const SHOP: &str = "plans.myshopify.com";
    let fake = FakeShopify::start().await;
    let app = configure(&fake, &[]).create();
    let (headers, body) = signed_webhook(
        "app_subscriptions/update",
        SHOP,
        "wh-plan-1",
        &json!({ "app_subscription": { "admin_graphql_api_id": "gid://shopify/AppSubscription/5", "name": "Pro", "status": "frozen" } }),
    );
    let mut request = app.post("/api/shopkit/webhooks").body(body);
    for (name, value) in headers {
        request = request.header(&name, value);
    }
    request.await.assert_ok();
    assert!(PLAN_CHANGES.lock().unwrap().contains(&(SHOP.to_owned(), "Pro".to_owned(), "FROZEN".to_owned())));
}

#[laravel::test]
async fn development_stores_can_get_free_access() {
    let fake = FakeShopify::start().await;
    fake.respond_with(|_, body| api(body, true));
    let app = configure(&fake, &[("SHOPKIT_FREE_FOR_DEV_STORES", "true")]).create();
    let token = app.scope(async || mint_session_token("dev.myshopify.com", "1", now(), 60)).await;
    app.get("/api/reports").token(&token).await.assert_ok().assert_see("Free (Development)");

    // Without the setting, the same store needs a plan.
    let app = configure(&fake, &[]).create();
    let token = app.scope(async || mint_session_token("dev2.myshopify.com", "1", now(), 60)).await;
    app.get("/api/reports").token(&token).await.assert_status(402);
}

#[laravel::test]
async fn custom_apps_use_the_configured_token_and_never_migrate_it() {
    let fake = FakeShopify::start().await;
    let token = fake.seed_legacy_token("single.myshopify.com");
    fake.respond_rest_with(|_| (200, json!({ "shop": { "name": "Single Store" } }), None));
    let app = configure(&fake, &[("SHOPIFY_SHOP_DOMAIN", "single"), ("SHOPIFY_ACCESS_TOKEN", &token)]).create();
    app.get("/api/store-name").await.assert_ok().assert_see("Single Store");
    assert_eq!(fake.exchanges(), 0, "a pinned token is never exchanged or migrated");
    assert_eq!(fake.current_access_token("single.myshopify.com"), Some(token));
}

#[laravel::test]
async fn single_store_routes_fail_clearly_when_not_configured() {
    let fake = FakeShopify::start().await;
    let app = configure(&fake, &[]).create();
    app.get("/api/store-name").await.assert_internal_server_error();
}

#[laravel::test]
async fn refresh_tokens_command_renews_tokens_close_to_expiry() {
    const SHOP: &str = "dormant.myshopify.com";
    let fake = FakeShopify::start().await;
    fake.respond_with(|_, body| api(body, false));
    let app = configure(&fake, &[]).create();
    let token = app.scope(async || mint_session_token(SHOP, "1", now(), 60)).await;
    app.get(format!("/?embedded=1&shop={SHOP}&id_token={token}")).await.assert_ok();

    app.command("shopkit:refresh-tokens --days 14").await.assert_successful();
    assert_eq!(fake.refreshes(), 0, "nothing is due yet");
    app.command("shopkit:refresh-tokens --days 100 --dry-run")
        .await
        .assert_successful()
        .assert_output_contains(&format!("would renew {SHOP}"));
    app.command(&format!("shopkit:refresh-tokens --days 100 --shop {SHOP}"))
        .await
        .assert_successful()
        .assert_output_contains(&format!("renewed {SHOP}"));
    assert_eq!(fake.refreshes(), 1);
}

#[laravel::test]
async fn migrate_tokens_command_moves_legacy_tokens() {
    const SHOP: &str = "legacy.myshopify.com";
    let fake = FakeShopify::start().await;
    let legacy = fake.seed_legacy_token(SHOP);
    let app = configure(&fake, &[("SHOPKIT_AUTO_MIGRATE_LEGACY", "false")]).create();
    app.scope(async || {
        let shopkit = laravel::resolve::<ShopKit>().await.unwrap();
        let token = shopkit::core::OfflineToken {
            access_token: shopkit::core::Secret::new(legacy.clone()),
            access_expires_at: None,
            refresh_token: None,
            refresh_expires_at: None,
            scopes: "read_products".into(),
            version: 0,
        };
        shopkit.tokens().store().save_offline(&ShopDomain::parse(SHOP).unwrap(), &token, None).await.unwrap();
    })
    .await;

    app.command("shopkit:migrate-tokens --dry-run")
        .await
        .assert_successful()
        .assert_output_contains(&format!("would migrate {SHOP}"));
    app.command("shopkit:migrate-tokens").await.assert_successful().assert_output_contains(&format!("migrated {SHOP}"));
    app.command("shopkit:migrate-tokens").await.assert_successful();
    assert_ne!(fake.current_access_token(SHOP), Some(legacy));
}

#[cfg(feature = "legacy-billing")]
#[laravel::test]
async fn declined_charges_go_to_the_declined_page() {
    use shopkit::core::billing::sign_return_state;
    use shopkit::core::secret::Secret;

    const SHOP: &str = "declined.myshopify.com";
    let fake = FakeShopify::start().await;
    fake.respond_with(|_, _| json!({ "node": null }));
    let app = Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_envs([
            ("APP_URL", "https://app.example"),
            ("DATABASE_URL", "sqlite::memory:"),
            ("SHOPIFY_API_KEY", CLIENT_ID),
            ("SHOPIFY_API_SECRET", CLIENT_SECRET),
            ("SHOPKIT_BILLING_DECLINED_URL", "https://app.example/declined"),
            ("SHOPKIT_SHOP_BASE_OVERRIDE", fake.base_url().as_str()),
        ])
        .with_providers(|providers| {
            providers.add(ShopKitServiceProvider::new().plan(shopkit::BillingPlan::monthly("Pro", "9.99", "USD")));
        })
        .refresh_database()
        .create();
    let token = app.scope(async || mint_session_token(SHOP, "1", now(), 60)).await;
    app.get("/api/shopkit/billing/subscribe?plan=nope").token(&token).await.assert_not_found(); // installs the shop
    let state = app
        .scope(async || {
            sign_return_state(&Secret::new(CLIENT_SECRET), &ShopDomain::parse(SHOP).unwrap(), "Pro", now() + 600)
        })
        .await;
    let encoded: String = url::form_urlencoded::byte_serialize(state.as_bytes()).collect();
    app.get(format!("/api/shopkit/billing/return?state={encoded}&charge_id=1"))
        .await
        .assert_status(302)
        .assert_header("location", "https://app.example/declined");
}
