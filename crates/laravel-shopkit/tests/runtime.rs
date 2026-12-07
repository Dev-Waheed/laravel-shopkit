//! Tests for the App Bridge head, queued install work, the plan check cache, online-token
//! clients, Liquid proxy answers, the cache token store and the welcome page.

#![allow(clippy::unwrap_used, missing_docs)]

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use laravel::axum::response::{Html, Response};
use laravel::container::Inject;
use laravel::db::{self, col};
use laravel::foundation::ApplicationBuilder;
use laravel::prelude::*;
use laravel::queue;
use laravel::testing::prelude::*;
use serde_json::{Value, json};
use shopkit::core::Secret;
use shopkit::core::tokens::{OfflineToken, SaveOutcome, TokenStore};
use shopkit::jobs::FinishInstall;
use shopkit::store::CacheTokenStore;
use shopkit::{AppProxy, EmbeddedPage, ShopDomain, ShopKit, ShopKitServiceProvider, Subscribed, VerifiedShop};
use shopkit_testing::{
    CLIENT_ID, CLIENT_SECRET, FakeShopify, SECOND_CLIENT_ID, SECOND_CLIENT_SECRET, mint_session_token,
    mint_session_token_with, signed_proxy_query, signed_webhook,
};

static INSTALLS: Mutex<Vec<String>> = Mutex::new(Vec::new());

async fn head(page: EmbeddedPage) -> laravel::Result<String> {
    page.app_bridge_head().await
}

async fn reports(paid: Subscribed) -> String {
    paid.subscription.name
}

/// Which token each client sends. Only a test may print a token.
async fn tokens(shop: VerifiedShop) -> laravel::Result<Json<Value>> {
    let offline = shop.admin().access_token().await?;
    let client = shop.admin_online().await?;
    let online = client.access_token().await?;
    let called = client.graphql("{ shop { myshopifyDomain } }").send().await?;
    Ok(Json(
        json!({ "offline": offline.expose(), "online": online.expose(), "called": called.data["shop"]["myshopifyDomain"] }),
    ))
}

async fn me(shop: VerifiedShop) -> String {
    shop.shop().to_string()
}

async fn proxy_liquid(proxy: AppProxy) -> Response {
    shopkit::liquid(format!("<p>{}</p>{{{{ shop.name }}}}", proxy.shop))
}

async fn welcome_with_nav(page: EmbeddedPage, shopkit: Inject<ShopKit>) -> laravel::Result<Html<String>> {
    shopkit::welcome_page(&page, &shopkit, &[("Settings", "/settings"), ("<b>Bold</b>", "/a?x=1&y=2")]).await
}

fn active_subscriptions_query(body: &Value) -> bool {
    body["query"].as_str().unwrap_or_default().contains("ShopKitActiveSubscriptions")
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
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_envs(envs)
        .with_providers(|providers| {
            providers.add(ShopKitServiceProvider::new().on_install(async |event| {
                INSTALLS.lock().unwrap().push(event.shop.to_string());
                Ok(())
            }));
        })
        .with_routing(|routing, _| {
            routing.web(|route| {
                route.get("/", shopkit::welcome);
                route.get("/nav", welcome_with_nav);
                route.get("/head", head);
                route.get("/apps/liquid", proxy_liquid);
            });
            routing.api(|route| {
                route.get("/reports", reports);
                route.get("/tokens", tokens);
                route.get("/me", me);
            });
        })
        .refresh_database()
}

fn now() -> i64 {
    laravel::now().timestamp().as_second()
}

fn installs(shop: &str) -> usize {
    INSTALLS.lock().unwrap().iter().filter(|s| *s == shop).count()
}

#[laravel::test]
async fn the_app_bridge_head_uses_the_shops_own_client_id() {
    const OTHER: &str = "client-two.myshopify.com";
    let fake = FakeShopify::start().await;
    let apps = format!("client-two={SECOND_CLIENT_ID}:{SECOND_CLIENT_SECRET}");
    let app = configure(&fake, &[("SHOPKIT_SHOP_APPS", &apps)]).create();
    let token = app
        .scope(async || mint_session_token_with(SECOND_CLIENT_ID, SECOND_CLIENT_SECRET, OTHER, "1", now(), 60))
        .await;
    app.get(format!("/head?embedded=1&shop={OTHER}&id_token={token}")).await.assert_ok().assert_see_html(&format!(
        r#"<meta name="shopify-api-key" content="{SECOND_CLIENT_ID}"><script src="https://cdn.shopify.com/shopifycloud/app-bridge.js"></script>"#
    ));

    // The bounce page uses the same tags.
    app.get("/shopkit/session-token?shopify-reload=https%3A%2F%2Fapp.example%2F").await.assert_ok().assert_see_html(
        &format!(r#"<meta name="shopify-api-key" content="{CLIENT_ID}"><script src="https://cdn.shopify.com/shopifycloud/app-bridge.js"></script>"#),
    );
}

#[laravel::test]
async fn install_work_is_queued_off_the_first_request() {
    const SHOP: &str = "queued-install.myshopify.com";
    let fake = FakeShopify::start().await;
    let app = configure(&fake, &[]).create();
    let queue = app.scope(async || queue::fake()).await;
    let token = app.scope(async || mint_session_token(SHOP, "1", now(), 60)).await;

    // The token exchange and the install record happen in the request...
    app.get("/api/me").token(&token).await.assert_ok().assert_see(SHOP);
    assert_eq!(fake.exchanges(), 1);
    let status: Option<String> = app
        .scope(async || db::table("shopkit_shops").filter(col("domain").eq(SHOP)).value("status").await.unwrap())
        .await;
    assert_eq!(status.as_deref(), Some("installed"));
    // ...the install hooks do not.
    assert_eq!(installs(SHOP), 0);
    queue.assert_pushed_times::<FinishInstall>(1);
    queue.assert_pushed_where::<FinishInstall>(|job| job.shop == SHOP);

    // A second request is not a new install.
    app.get("/api/me").token(&token).await.assert_ok();
    queue.assert_pushed_times::<FinishInstall>(1);

    // The worker runs the hooks.
    app.job(FinishInstall { shop: SHOP.to_owned() }).await.assert_succeeded();
    assert_eq!(installs(SHOP), 1);
}

#[laravel::test]
async fn plan_checks_are_cached_until_the_plan_changes() {
    const SHOP: &str = "cached-plan.myshopify.com";
    static PLAN_QUERIES: AtomicUsize = AtomicUsize::new(0);
    let fake = FakeShopify::start().await;
    fake.respond_with(|_, body| {
        if active_subscriptions_query(body) {
            PLAN_QUERIES.fetch_add(1, Ordering::SeqCst);
            json!({ "currentAppInstallation": { "activeSubscriptions": [
                { "id": "gid://shopify/AppSubscription/1", "name": "Pro", "status": "ACTIVE", "test": false }
            ] } })
        } else {
            json!({})
        }
    });
    let app = configure(&fake, &[]).create();
    let token = app.scope(async || mint_session_token(SHOP, "1", now(), 60)).await;

    app.get("/api/reports").token(&token).await.assert_ok().assert_see("Pro");
    app.get("/api/reports").token(&token).await.assert_ok().assert_see("Pro");
    assert_eq!(PLAN_QUERIES.load(Ordering::SeqCst), 1, "the second check is served from the cache");

    // `app_subscriptions/update` clears it.
    let (headers, body) = signed_webhook(
        "app_subscriptions/update",
        SHOP,
        "wh-plan-cache",
        &json!({ "app_subscription": { "admin_graphql_api_id": "gid://shopify/AppSubscription/1", "name": "Pro", "status": "cancelled" } }),
    );
    let mut request = app.post("/api/shopkit/webhooks").body(body);
    for (name, value) in headers {
        request = request.header(&name, value);
    }
    request.await.assert_ok();
    app.get("/api/reports").token(&token).await.assert_ok();
    assert_eq!(PLAN_QUERIES.load(Ordering::SeqCst), 2);

    // And it expires.
    app.get("/api/reports").token(&token).await.assert_ok();
    assert_eq!(PLAN_QUERIES.load(Ordering::SeqCst), 2);
    app.travel(61.seconds());
    let token = app.scope(async || mint_session_token(SHOP, "1", now(), 60)).await;
    app.get("/api/reports").token(&token).await.assert_ok();
    assert_eq!(PLAN_QUERIES.load(Ordering::SeqCst), 3);
}

#[laravel::test]
async fn the_plan_cache_can_be_turned_off_and_never_caches_a_refusal() {
    const SHOP: &str = "uncached-plan.myshopify.com";
    static PLAN_QUERIES: AtomicUsize = AtomicUsize::new(0);
    static PAID: AtomicUsize = AtomicUsize::new(0);
    let fake = FakeShopify::start().await;
    fake.respond_with(|_, body| {
        if active_subscriptions_query(body) {
            PLAN_QUERIES.fetch_add(1, Ordering::SeqCst);
            let list = if PAID.load(Ordering::SeqCst) > 0 {
                json!([{ "id": "gid://shopify/AppSubscription/2", "name": "Pro", "status": "ACTIVE", "test": false }])
            } else {
                json!([])
            };
            json!({ "currentAppInstallation": { "activeSubscriptions": list } })
        } else {
            json!({})
        }
    });
    let app = configure(&fake, &[("SHOPKIT_PLAN_CACHE_TTL", "0")]).create();
    let token = app.scope(async || mint_session_token(SHOP, "1", now(), 60)).await;

    app.get("/api/reports").token(&token).await.assert_status(402);
    PAID.store(1, Ordering::SeqCst);
    app.get("/api/reports").token(&token).await.assert_ok();
    app.get("/api/reports").token(&token).await.assert_ok();
    assert_eq!(PLAN_QUERIES.load(Ordering::SeqCst), 3, "every check asks Shopify");
}

#[laravel::test]
async fn admin_online_acts_as_the_staff_member() {
    const SHOP: &str = "online.myshopify.com";
    let fake = FakeShopify::start().await;
    let app = configure(&fake, &[]).create();
    let token = app.scope(async || mint_session_token(SHOP, "42", now(), 60)).await;
    let response = app.get("/api/tokens").token(&token).await;
    response.assert_ok();
    let body = response.json();
    assert_eq!(body["online"], "shpua_online");
    assert_ne!(body["offline"], body["online"]);
    assert_eq!(body["called"], SHOP, "the online client reaches the Admin API");
    assert_eq!(fake.exchanges(), 2, "one offline and one online exchange");

    // The online token is stored and reused.
    app.get("/api/tokens").token(&token).await.assert_ok();
    assert_eq!(fake.exchanges(), 2);
}

#[laravel::test]
async fn app_proxy_liquid_answers_have_the_liquid_content_type() {
    const SHOP: &str = "liquid.myshopify.com";
    let fake = FakeShopify::start().await;
    let app = configure(&fake, &[]).create();
    let query = app.scope(async || signed_proxy_query(SHOP, now(), &[])).await;
    app.get(format!("/apps/liquid?{query}"))
        .await
        .assert_ok()
        .assert_header("content-type", "application/liquid")
        .assert_see_html(&format!("<p>{SHOP}</p>{{{{ shop.name }}}}"));
}

#[laravel::test]
async fn the_cache_token_store_keeps_encrypted_tokens_out_of_the_database() {
    const SHOP: &str = "cached-tokens.myshopify.com";
    let fake = FakeShopify::start().await;
    let app = configure(&fake, &[("SHOPKIT_TOKEN_STORE", "cache")]).create();
    let token = app.scope(async || mint_session_token(SHOP, "42", now(), 60)).await;

    app.get("/api/tokens").token(&token).await.assert_ok();
    app.get("/api/tokens").token(&token).await.assert_ok();
    assert_eq!(fake.exchanges(), 2, "offline and online tokens are read back from the cache");

    let rows = app
        .scope(async || db::table("shopkit_offline_tokens").filter(col("shop_domain").eq(SHOP)).count().await.unwrap())
        .await;
    assert_eq!(rows, 0);
    let (offline, online): (Option<Value>, Option<Value>) = app
        .scope(async || {
            (
                laravel::cache::get(&format!("shopkit:tokens:offline:{SHOP}")).await.unwrap(),
                laravel::cache::get(&format!("shopkit:tokens:online:{SHOP}")).await.unwrap(),
            )
        })
        .await;
    let (offline, online) = (offline.unwrap().to_string(), online.unwrap().to_string());
    assert!(!offline.contains("shpat_") && !offline.contains("shprt_"), "offline token stored in plain text");
    assert!(online.contains("\"42\"") && !online.contains("shpua_"), "online token stored in plain text");

    // `app/scopes_update` reaches the cached token.
    let (headers, body) = signed_webhook(
        "app/scopes_update",
        SHOP,
        "wh-cache-scopes",
        &json!({ "previous": ["read_products"], "current": ["read_products", "write_orders"] }),
    );
    let mut request = app.post("/api/shopkit/webhooks").body(body);
    for (name, value) in headers {
        request = request.header(&name, value);
    }
    request.await.assert_ok();
    let scopes: Option<Value> =
        app.scope(async || laravel::cache::get(&format!("shopkit:tokens:offline:{SHOP}")).await.unwrap()).await;
    assert_eq!(scopes.unwrap()["scopes"], "read_products,write_orders");

    // `app/uninstalled` forgets them.
    let (headers, body) = signed_webhook("app/uninstalled", SHOP, "wh-cache-uninstall", &json!({ "id": 1 }));
    let mut request = app.post("/api/shopkit/webhooks").body(body);
    for (name, value) in headers {
        request = request.header(&name, value);
    }
    request.await.assert_ok();
    let gone: (bool, bool) = app
        .scope(async || {
            (
                laravel::cache::has(&format!("shopkit:tokens:offline:{SHOP}")).await.unwrap(),
                laravel::cache::has(&format!("shopkit:tokens:online:{SHOP}")).await.unwrap(),
            )
        })
        .await;
    assert_eq!(gone, (false, false));
}

#[laravel::test]
async fn the_cache_token_store_refuses_stale_versions() {
    let fake = FakeShopify::start().await;
    let app = configure(&fake, &[]).create();
    let outcomes = app
        .scope(async || {
            let store = CacheTokenStore::new(None);
            let shop = ShopDomain::parse("versions.myshopify.com").unwrap();
            let token = OfflineToken {
                access_token: Secret::new("shpat_one"),
                access_expires_at: Some(now() + 3600),
                refresh_token: Some(Secret::new("shprt_one")),
                refresh_expires_at: Some(now() + 86_400),
                scopes: "read_products".to_owned(),
                version: 0,
            };
            let first = store.save_offline(&shop, &token, None).await.unwrap();
            let stale = store.save_offline(&shop, &token, Some(5)).await.unwrap();
            let next = store.save_offline(&shop, &token, Some(1)).await.unwrap();
            let read = store.offline(&shop).await.unwrap().unwrap();
            (first, stale, next, read.version, read.access_token.expose().to_owned())
        })
        .await;
    assert_eq!(outcomes.0, SaveOutcome::Saved(1));
    assert_eq!(outcomes.1, SaveOutcome::Conflict);
    assert_eq!(outcomes.2, SaveOutcome::Saved(2));
    assert_eq!(outcomes.3, 2);
    assert_eq!(outcomes.4, "shpat_one");
}

#[laravel::test]
async fn the_welcome_page_shows_the_install_and_escapes_nav_links() {
    const SHOP: &str = "welcome.myshopify.com";
    let fake = FakeShopify::start().await;
    let app = configure(&fake, &[]).create();
    let token = app.scope(async || mint_session_token(SHOP, "1", now(), 60)).await;

    let page = app.get(format!("/?embedded=1&shop={SHOP}&id_token={token}")).await;
    page.assert_ok()
        .assert_see("ShopKit is installed")
        .assert_see(&format!("Everything is working on {SHOP}."))
        .assert_see_html(&format!(r#"<meta name="shopify-api-key" content="{CLIENT_ID}">"#))
        .assert_see("polaris.js")
        .assert_see("/api/shopkit/webhooks");
    assert!(!page.text().contains("<s-app-nav>"), "no nav without links");

    let token = app.scope(async || mint_session_token(SHOP, "1", now(), 60)).await;
    app.get(format!("/nav?embedded=1&shop={SHOP}&id_token={token}"))
        .await
        .assert_ok()
        .assert_see_html(r#"<s-app-nav><s-link href="/" rel="home">Home</s-link>"#)
        .assert_see_html(r#"<s-link href="/settings">Settings</s-link>"#)
        .assert_see_html(r#"<s-link href="/a?x=1&amp;y=2">&lt;b&gt;Bold&lt;/b&gt;</s-link>"#)
        .assert_dont_see_html("<b>Bold</b>");
}

#[laravel::test]
async fn token_commands_find_shops_when_tokens_live_in_the_cache() {
    const SHOP: &str = "cached-renewal.myshopify.com";
    let fake = FakeShopify::start().await;
    let app = configure(&fake, &[("SHOPKIT_TOKEN_STORE", "cache")]).create();
    let token = app.scope(async || mint_session_token(SHOP, "42", now(), 60)).await;
    app.get("/api/tokens").token(&token).await.assert_ok();

    app.command("shopkit:refresh-tokens --days 100 --dry-run")
        .await
        .assert_successful()
        .assert_output_contains(&format!("would renew {SHOP}"));
    app.command("shopkit:refresh-tokens --days 100")
        .await
        .assert_successful()
        .assert_output_contains(&format!("renewed {SHOP}"));
    assert_eq!(fake.refreshes(), 1, "the cached token was renewed");
    app.command("shopkit:migrate-tokens").await.assert_successful().assert_output_contains(&format!("skipped {SHOP}"));
}
