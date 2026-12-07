//! Security and behaviour tests against the fake Shopify server.
//! Threat IDs (T1–T12) refer to `spec/SPEC.md`, section 10.

#![allow(clippy::unwrap_used, missing_docs)]

use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use shopkit_core::clock::ManualClock;
use shopkit_core::oauth::TokenClient;
use shopkit_core::tokens::MemoryTokenStore;
use shopkit_core::webhooks::{MemoryReceiptStore, Receipt, ReceiptStore, WebhookHeaders, verify_delivery};
use shopkit_core::{AdminClient, GraphqlError, ShopDomain, Throttle, TokenError, TokenManager};
use shopkit_testing::{FakeShopify, mint_session_token, signed_webhook};

const NOW: i64 = 1_800_000_000;
const SHOP: &str = "cool.myshopify.com";

struct Harness {
    fake: FakeShopify,
    clock: ManualClock,
    manager: TokenManager,
}

async fn harness() -> Harness {
    let fake = FakeShopify::start().await;
    let clock = ManualClock::new(NOW);
    let manager = TokenManager::new(
        Arc::new(fake.app_config()),
        Arc::new(MemoryTokenStore::new()),
        TokenClient::default(),
        Arc::new(clock.clone()),
    );
    Harness { fake, clock, manager }
}

impl Harness {
    async fn install(&self, shop: &str) {
        let token = mint_session_token(shop, "42", NOW, 60);
        let claims = self.manager.config().session_token_verifier().verify(&token, self.clock.now()).unwrap();
        let installed = self.manager.ensure_installed(&claims, &token).await.unwrap();
        assert!(installed.token.is_expiring(), "new installs always get expiring tokens");
    }

    fn admin(&self, shop: &str) -> AdminClient {
        AdminClient::for_established_shop(
            ShopDomain::parse(shop).unwrap(),
            self.manager.clone(),
            reqwest::Client::new(),
            Throttle::default(),
        )
    }
}

use shopkit_core::clock::Clock as _;

#[tokio::test]
async fn install_exchanges_once_then_reuses_the_token() {
    let h = harness().await;
    let token = mint_session_token(SHOP, "42", NOW, 60);
    let claims = h.manager.config().session_token_verifier().verify(&token, NOW).unwrap();

    let first = h.manager.ensure_installed(&claims, &token).await.unwrap();
    assert!(first.newly_installed);
    let second = h.manager.ensure_installed(&claims, &token).await.unwrap();
    assert!(!second.newly_installed);
    assert_eq!(h.fake.exchanges(), 1);
}

#[tokio::test]
async fn stale_session_token_is_reported_for_retry() {
    let h = harness().await;
    let token = mint_session_token(SHOP, "42", NOW, 60);
    let claims = h.manager.config().session_token_verifier().verify(&token, NOW).unwrap();
    let error = h.manager.ensure_installed(&claims, "stale").await.unwrap_err();
    assert!(matches!(error, TokenError::Exchange(shopkit_core::oauth::ExchangeError::InvalidSubjectToken)));
}

#[tokio::test]
async fn expiring_token_is_refreshed_before_expiry() {
    let h = harness().await;
    h.install(SHOP).await;
    let before = h.fake.current_access_token(SHOP).unwrap();

    h.clock.advance(3600 - 200); // inside the 300 s refresh window
    let fresh = h.manager.fresh_offline(&ShopDomain::parse(SHOP).unwrap()).await.unwrap();
    assert_eq!(h.fake.refreshes(), 1);
    assert_ne!(fresh.access_token.expose(), before);
    assert_eq!(Some(fresh.access_token.expose().to_owned()), h.fake.current_access_token(SHOP));
}

/// T12: concurrent requests must not race the refresh. Shopify retires the previous
/// token, so a second refresh with the same refresh token would fail or lock the shop out.
#[tokio::test]
async fn t12_concurrent_requests_cause_exactly_one_refresh() {
    let h = harness().await;
    h.install(SHOP).await;
    h.fake.set_refresh_delay(Duration::from_millis(100));
    h.clock.advance(3600);

    let shop = ShopDomain::parse(SHOP).unwrap();
    let tasks: Vec<_> = (0..50)
        .map(|_| {
            let manager = h.manager.clone();
            let shop = shop.clone();
            tokio::spawn(async move { manager.fresh_offline(&shop).await })
        })
        .collect();
    let mut tokens = Vec::new();
    for task in tasks {
        tokens.push(task.await.unwrap().unwrap().access_token.expose().to_owned());
    }
    assert_eq!(h.fake.refreshes(), 1, "exactly one refresh call");
    tokens.dedup();
    assert_eq!(tokens.len(), 1, "everyone got the same fresh token");
}

/// Two managers sharing a store stand in for two servers. Compare-and-swap on the token
/// version means the loser re-reads the winner's token instead of overwriting it.
#[tokio::test]
async fn t12_two_servers_sharing_a_store_do_not_overwrite_each_other() {
    let fake = FakeShopify::start().await;
    let clock = ManualClock::new(NOW);
    let store: Arc<MemoryTokenStore> = Arc::new(MemoryTokenStore::new());
    let make = || {
        TokenManager::new(Arc::new(fake.app_config()), store.clone(), TokenClient::default(), Arc::new(clock.clone()))
    };
    let (a, b) = (make(), make());
    let token = mint_session_token(SHOP, "42", NOW, 60);
    let claims = a.config().session_token_verifier().verify(&token, NOW).unwrap();
    a.ensure_installed(&claims, &token).await.unwrap();
    fake.set_refresh_delay(Duration::from_millis(100));
    clock.advance(3600);

    let shop = ShopDomain::parse(SHOP).unwrap();
    let (ra, rb) = tokio::join!(a.fresh_offline(&shop), b.fresh_offline(&shop));
    let (ra, rb) = (ra.unwrap(), rb.unwrap());
    assert_eq!(ra.access_token, rb.access_token);
    assert_eq!(Some(ra.access_token.expose().to_owned()), fake.current_access_token(SHOP));
}

#[tokio::test]
async fn expired_refresh_token_requires_reauthorization() {
    let h = harness().await;
    h.install(SHOP).await;
    h.clock.advance(7_776_000 + 1);
    let error = h.manager.fresh_offline(&ShopDomain::parse(SHOP).unwrap()).await.unwrap_err();
    assert!(matches!(error, TokenError::ReauthorizationRequired(_)));
}

#[tokio::test]
async fn uninstalled_shop_has_no_token() {
    let h = harness().await;
    h.install(SHOP).await;
    let shop = ShopDomain::parse(SHOP).unwrap();
    h.manager.forget(&shop).await.unwrap();
    assert!(matches!(h.manager.fresh_offline(&shop).await, Err(TokenError::NotInstalled(_))));
}

#[tokio::test]
async fn graphql_query_uses_the_shops_token() {
    let h = harness().await;
    h.install(SHOP).await;
    let response = h.admin(SHOP).graphql("{ shop { myshopifyDomain } }").send().await.unwrap();
    assert_eq!(response.data["shop"]["myshopifyDomain"], SHOP);
}

#[tokio::test]
async fn graphql_401_refreshes_once_and_retries() {
    let h = harness().await;
    h.install(SHOP).await;
    h.fake.revoke_access_token(SHOP);
    let response = h.admin(SHOP).graphql("{ shop { id } }").send().await.unwrap();
    assert_eq!(response.data["shop"]["myshopifyDomain"], SHOP);
    assert_eq!(h.fake.refreshes(), 1);
    assert_eq!(h.fake.graphql_calls(), 2);
}

#[tokio::test]
async fn graphql_throttled_requests_are_retried() {
    let h = harness().await;
    h.install(SHOP).await;
    h.fake.throttle_next(2);
    let response = h.admin(SHOP).graphql("{ shop { id } }").send().await.unwrap();
    assert_eq!(response.data["shop"]["myshopifyDomain"], SHOP);
    assert_eq!(h.fake.graphql_calls(), 3);

    h.fake.throttle_next(10);
    let error = h.admin(SHOP).graphql("{ shop { id } }").send().await.unwrap_err();
    assert!(matches!(error, GraphqlError::Throttled));
}

/// T1/T6: a client for shop A can never use shop B's token, because the shop comes from
/// the established identity, not from request input.
#[tokio::test]
async fn t1_clients_are_bound_to_their_shop() {
    let h = harness().await;
    h.install(SHOP).await;
    h.install("other.myshopify.com").await;
    let a = h.admin(SHOP).graphql("{ shop { id } }").send().await.unwrap();
    let b = h.admin("other.myshopify.com").graphql("{ shop { id } }").send().await.unwrap();
    assert_eq!(a.data["shop"]["myshopifyDomain"], SHOP);
    assert_eq!(b.data["shop"]["myshopifyDomain"], "other.myshopify.com");
    let not_installed = h.admin("ghost.myshopify.com").graphql("{ shop { id } }").send().await.unwrap_err();
    assert!(matches!(not_installed, GraphqlError::Token(TokenError::NotInstalled(_))));
}

/// T8 and T9: forged and replayed webhooks.
#[tokio::test]
async fn t8_t9_webhooks_are_verified_and_deduplicated() {
    let h = harness().await;
    let config = h.manager.config();
    let (headers, body) = signed_webhook("orders/create", SHOP, "wh-1", &json!({ "id": 1 }));
    let lookup = |headers: &Vec<(String, String)>| {
        let headers = headers.clone();
        WebhookHeaders::read(move |name| {
            headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.clone())
        })
    };

    let verified = verify_delivery(config, &lookup(&headers), &body).unwrap();
    assert_eq!(verified.topic, "orders/create");
    assert_eq!(verified.shop.as_str(), SHOP);

    // T8: re-serialised body fails.
    let reformatted = serde_json::to_vec_pretty(&json!({ "id": 1 })).unwrap();
    assert!(verify_delivery(config, &lookup(&headers), &reformatted).is_err());

    // T8: a valid signature cannot be moved to another shop's header... the shop header
    // is not signed, so the shop must also be a valid domain; changing the body fails.
    let tampered = br#"{"id":2}"#;
    assert!(verify_delivery(config, &lookup(&headers), tampered).is_err());

    // T9: the same webhook ID is processed once.
    let receipts = MemoryReceiptStore::default();
    assert_eq!(receipts.record(&verified).await.unwrap(), Receipt::New);
    assert_eq!(receipts.record(&verified).await.unwrap(), Receipt::Duplicate);
}

/// T11: tokens never show up in Debug output.
#[tokio::test]
async fn t11_tokens_are_redacted_in_debug_output() {
    let h = harness().await;
    h.install(SHOP).await;
    let token = h.manager.fresh_offline(&ShopDomain::parse(SHOP).unwrap()).await.unwrap();
    let debug = format!("{token:?} {:?}", h.manager.config());
    assert!(!debug.contains("shpat_"), "{debug}");
    assert!(!debug.contains("shprt_"), "{debug}");
    assert!(!debug.contains(shopkit_testing::CLIENT_SECRET), "{debug}");
}

#[tokio::test]
async fn legacy_tokens_can_be_migrated() {
    let h = harness().await;
    let shop = ShopDomain::parse(SHOP).unwrap();
    // Seed a legacy token through an authorization-code install without `expiring`.
    let legacy = shopkit_core::OfflineToken {
        access_token: shopkit_core::Secret::new("legacy"),
        access_expires_at: None,
        refresh_token: None,
        refresh_expires_at: None,
        scopes: "read_products".into(),
        version: 0,
    };
    h.manager.store().save_offline(&shop, &legacy, None).await.unwrap();
    // The fake only accepts the subject token it issued, so this one is refused.
    assert!(h.manager.migrate_legacy(&shop).await.is_err());

    // Opening the app in the admin upgrades the legacy token through token exchange.
    h.install(SHOP).await;
    assert!(h.manager.fresh_offline(&shop).await.unwrap().is_expiring());
    assert!(!h.manager.migrate_legacy(&shop).await.unwrap(), "nothing left to migrate");
}

#[tokio::test]
async fn legacy_migration_succeeds_and_old_token_stops_working() {
    let h = harness().await;
    let shop = ShopDomain::parse(SHOP).unwrap();
    let legacy = h.fake.seed_legacy_token(SHOP);
    let token = shopkit_core::OfflineToken {
        access_token: shopkit_core::Secret::new(legacy.clone()),
        access_expires_at: None,
        refresh_token: None,
        refresh_expires_at: None,
        scopes: "read_products".into(),
        version: 0,
    };
    h.manager.store().save_offline(&shop, &token, None).await.unwrap();
    assert!(h.manager.migrate_legacy(&shop).await.unwrap());
    let migrated = h.manager.fresh_offline(&shop).await.unwrap();
    assert!(migrated.is_expiring() && migrated.refresh_token.is_some());
    assert_ne!(Some(legacy), h.fake.current_access_token(SHOP));
    h.admin(SHOP).graphql("{ shop { id } }").send().await.unwrap();
}

#[tokio::test]
async fn online_tokens_are_exchanged_and_cached() {
    let h = harness().await;
    let token = mint_session_token(SHOP, "42", NOW, 60);
    let claims = h.manager.config().session_token_verifier().verify(&token, NOW).unwrap();
    let online = h.manager.online(&claims, &token).await.unwrap();
    assert_eq!(online.user_id, "42");
    h.manager.online(&claims, &token).await.unwrap();
    assert_eq!(h.fake.exchanges(), 1);
}

/// T4: a charge ID from another shop is not visible with this shop's token, and a plan
/// name mismatch is refused.
#[cfg(feature = "legacy-billing")]
#[tokio::test]
async fn t4_billing_return_checks_shop_and_plan() {
    use shopkit_core::billing::legacy::verify_return;

    let h = harness().await;
    h.install(SHOP).await;
    h.fake.respond_with(|shop, body| {
        let id = body["variables"]["id"].as_str().unwrap_or_default();
        // Only this shop's own charge 1 exists.
        if shop == SHOP && id == "gid://shopify/AppSubscription/1" {
            json!({ "node": { "id": id, "name": "Pro", "status": "ACTIVE", "test": false } })
        } else {
            json!({ "node": null })
        }
    });
    let admin = h.admin(SHOP);
    assert_eq!(verify_return(&admin, "1", "Pro").await.unwrap().unwrap().name, "Pro");
    assert!(verify_return(&admin, "1", "Enterprise").await.unwrap().is_none(), "plan swap refused");
    assert!(verify_return(&admin, "2", "Pro").await.unwrap().is_none(), "another shop's charge refused");
    assert!(verify_return(&admin, "1 OR 1=1", "Pro").await.unwrap().is_none(), "junk id refused");
}

#[tokio::test]
async fn app_pricing_gate() {
    use shopkit_core::billing::{PlanCheck, check_plan};

    let h = harness().await;
    h.install(SHOP).await;
    h.fake.respond_with(|_, _| {
        json!({ "currentAppInstallation": { "activeSubscriptions": [
            { "id": "gid://shopify/AppSubscription/9", "name": "Pro", "status": "ACTIVE", "test": false }
        ]}})
    });
    let admin = h.admin(SHOP);
    assert!(matches!(check_plan(&admin, &["Pro"], "my-app", false).await.unwrap(), PlanCheck::Allowed(_)));
    assert_eq!(
        check_plan(&admin, &["Enterprise"], "my-app", false).await.unwrap(),
        PlanCheck::ChoosePlan("https://admin.shopify.com/store/cool/charges/my-app/pricing_plans".into())
    );
}

#[tokio::test]
async fn legacy_tokens_migrate_automatically_on_first_api_call() {
    let h = harness().await;
    let shop = ShopDomain::parse(SHOP).unwrap();
    let legacy = h.fake.seed_legacy_token(SHOP);
    let token = shopkit_core::OfflineToken {
        access_token: shopkit_core::Secret::new(legacy.clone()),
        access_expires_at: None,
        refresh_token: None,
        refresh_expires_at: None,
        scopes: "read_products".into(),
        version: 0,
    };
    h.manager.store().save_offline(&shop, &token, None).await.unwrap();
    h.admin(SHOP).graphql("{ shop { id } }").send().await.unwrap();
    assert!(h.manager.store().offline(&shop).await.unwrap().unwrap().is_expiring());
    assert_ne!(Some(legacy), h.fake.current_access_token(SHOP));
}

#[tokio::test]
async fn dormant_shops_are_renewed_before_the_refresh_token_expires() {
    let h = harness().await;
    h.install(SHOP).await;
    let shop = ShopDomain::parse(SHOP).unwrap();
    // 30 days in: the refresh token has 60 days left, outside a 14-day window.
    h.clock.advance(30 * 86_400);
    assert!(!h.manager.renew_if_dormant(&shop, 14 * 86_400).await.unwrap());
    // 80 days in: 10 days left, inside the window.
    h.clock.advance(50 * 86_400);
    assert!(h.manager.renew_if_dormant(&shop, 14 * 86_400).await.unwrap());
    let renewed = h.manager.store().offline(&shop).await.unwrap().unwrap();
    assert!(renewed.refresh_expires_at.unwrap() > h.clock.now() + 80 * 86_400);
    assert_eq!(h.fake.refreshes(), 1);
}

#[tokio::test]
async fn lost_migration_result_is_recovered_from_the_legacy_backup() {
    let h = harness().await;
    let shop = ShopDomain::parse(SHOP).unwrap();
    let legacy = h.fake.seed_legacy_token(SHOP);
    let token = shopkit_core::OfflineToken {
        access_token: shopkit_core::Secret::new(legacy.clone()),
        access_expires_at: None,
        refresh_token: None,
        refresh_expires_at: None,
        scopes: "read_products".into(),
        version: 0,
    };
    h.manager.store().save_offline(&shop, &token, None).await.unwrap();
    assert!(!h.manager.recover_migration(&shop).await.unwrap(), "nothing to recover before a migration");
    assert!(h.manager.migrate_legacy(&shop).await.unwrap());
    let migrated = h.manager.fresh_offline(&shop).await.unwrap();

    // The migrated pair is lost, say a database restored from before the migration. The
    // legacy token is revoked, so the shop is stuck until the result is recovered.
    h.manager.store().save_offline(&shop, &token, None).await.unwrap();
    assert!(h.manager.migrate_legacy(&shop).await.unwrap(), "a retry replays Shopify's answer");
    h.manager.store().save_offline(&shop, &token, None).await.unwrap();
    assert!(h.manager.recover_migration(&shop).await.unwrap());
    let recovered = h.manager.fresh_offline(&shop).await.unwrap();
    assert_eq!(recovered.access_token.expose(), migrated.access_token.expose());
    assert!(recovered.is_expiring());
    h.admin(SHOP).graphql("{ shop { id } }").send().await.unwrap();

    h.manager.forget(&shop).await.unwrap();
    assert!(!h.manager.recover_migration(&shop).await.unwrap(), "uninstall drops the backup");
}

#[tokio::test]
async fn refused_webhook_subscriptions_are_reported_as_failed() {
    use shopkit_core::webhooks::register_subscriptions;
    let h = harness().await;
    h.install(SHOP).await;
    h.fake.respond_with(|_, body| {
        let topic = body["variables"]["topic"].as_str().unwrap_or_default().to_owned();
        match topic.as_str() {
            "ORDERS_CREATE" => json!({ "webhookSubscriptionCreate": {
                "webhookSubscription": { "id": "gid://shopify/WebhookSubscription/1" }, "userErrors": [] } }),
            "ORDERS_PAID" => json!({ "webhookSubscriptionCreate": {
                "webhookSubscription": null, "userErrors": [{ "field": ["topic"], "message": "Address for this topic has already been taken" }] } }),
            "CUSTOMERS_CREATE" => json!({ "webhookSubscriptionCreate": {
                "webhookSubscription": null, "userErrors": [{ "field": ["topic"], "message": "Access denied for topic" }] } }),
            _ => json!({ "webhookSubscriptionCreate": { "webhookSubscription": null, "userErrors": [] } }),
        }
    });
    let topics: Vec<String> = ["orders/create", "orders/paid", "customers/create", "products/update"]
        .iter()
        .map(|t| (*t).to_owned())
        .collect();
    let failed = register_subscriptions(&h.admin(SHOP), &topics, "https://app.example/webhooks").await.unwrap();
    let failed_topics: Vec<&str> = failed.iter().map(|(t, _)| t.as_str()).collect();
    assert_eq!(failed_topics, ["customers/create", "products/update"]);
    assert!(failed[0].1.contains("Access denied"));
    assert!(failed[1].1.contains("no subscription"));
}

#[tokio::test]
async fn webhook_subscriptions_left_on_an_old_host_are_moved() {
    use shopkit_core::webhooks::{WebhookSubscription, register_subscriptions};
    let h = harness().await;
    h.install(SHOP).await;
    let calls = Arc::new(std::sync::Mutex::new(Vec::<serde_json::Value>::new()));
    let seen = calls.clone();
    h.fake.respond_with(move |_, body| {
        let query = body["query"].as_str().unwrap_or_default();
        if query.contains("webhookSubscriptions(") {
            return json!({ "webhookSubscriptions": {
                "nodes": [
                    { "id": "gid://shopify/WebhookSubscription/1", "topic": "ORDERS_CREATE", "uri": "https://old-tunnel.example/api/shopkit/webhooks" },
                    { "id": "gid://shopify/WebhookSubscription/2", "topic": "ORDERS_PAID", "uri": "https://app.example/api/shopkit/webhooks" },
                    { "id": "gid://shopify/WebhookSubscription/3", "topic": "PRODUCTS_UPDATE", "uri": "https://other-app.example/hooks" },
                    { "id": "gid://shopify/WebhookSubscription/4", "topic": "ORDERS_FULFILLED", "uri": "https://old-tunnel.example/api/shopkit/webhooks" },
                ],
                "pageInfo": { "hasNextPage": false, "endCursor": null },
            } });
        }
        seen.lock().unwrap().push(body.clone());
        let answer = json!({ "webhookSubscription": { "id": "gid://shopify/WebhookSubscription/9" }, "userErrors": [] });
        if query.contains("webhookSubscriptionUpdate") {
            json!({ "webhookSubscriptionUpdate": answer })
        } else {
            json!({ "webhookSubscriptionCreate": answer })
        }
    });
    let subscriptions = [
        WebhookSubscription::new("orders/create"),
        WebhookSubscription::new("orders/paid"),
        WebhookSubscription::new("products/update"),
        WebhookSubscription::new("orders/fulfilled").uri("pubsub://project:orders"),
    ];
    let failed = register_subscriptions(&h.admin(SHOP), &subscriptions, "https://app.example/api/shopkit/webhooks")
        .await
        .unwrap();
    assert!(failed.is_empty(), "{failed:?}");

    let calls = calls.lock().unwrap().clone();
    let summary: Vec<(bool, serde_json::Value)> = calls
        .iter()
        .map(|c| {
            let update = c["query"].as_str().unwrap_or_default().contains("webhookSubscriptionUpdate");
            (update, if update { c["variables"]["id"].clone() } else { c["variables"]["topic"].clone() })
        })
        .collect();
    assert_eq!(
        summary,
        [
            // Same path on an old host: moved, not duplicated.
            (true, json!("gid://shopify/WebhookSubscription/1")),
            // Already at this URL: nothing sent. Another app's endpoint: left alone.
            (false, json!("PRODUCTS_UPDATE")),
            // Its own destination: never moved to ShopKit's endpoint.
            (false, json!("ORDERS_FULFILLED")),
        ]
    );
    assert_eq!(calls[0]["variables"]["sub"]["uri"], "https://app.example/api/shopkit/webhooks");
    assert_eq!(calls[2]["variables"]["sub"]["uri"], "pubsub://project:orders");
}

async fn harness_with_app_key() -> (Harness, shopkit_core::app_only::AppKey) {
    let fake = FakeShopify::start().await;
    let key = shopkit_core::app_only::AppKey::generate("shopkit-test").unwrap();
    fake.register_app_key(&key.public_jwk());
    let mut config = fake.app_config();
    config.app_key = Some(Arc::new(key.clone()));
    let clock = ManualClock::new(NOW);
    let manager = TokenManager::new(
        Arc::new(config),
        Arc::new(MemoryTokenStore::new()),
        TokenClient::default(),
        Arc::new(clock.clone()),
    );
    (Harness { fake, clock, manager }, key)
}

#[tokio::test]
async fn dead_refresh_token_falls_back_to_application_only_tokens() {
    let (h, _key) = harness_with_app_key().await;
    let shop = ShopDomain::parse(SHOP).unwrap();
    h.install(SHOP).await;
    // The access token runs out and the refresh token is gone (expired, lost, revoked).
    h.fake.revoke_refresh_token(SHOP);
    h.clock.advance(2 * 3600);

    h.admin(SHOP).graphql("{ shop { id } }").send().await.unwrap();
    assert!(h.manager.is_app_only(&shop));
    assert_eq!(h.fake.app_only_issued(), 1);
    h.admin(SHOP).graphql("{ shop { id } }").send().await.unwrap();
    assert_eq!(h.fake.app_only_issued(), 1, "the token is cached until it nears expiry");

    // An hour later a new one is signed; the old one is not needed for that.
    h.clock.advance(3600);
    h.admin(SHOP).graphql("{ shop { id } }").send().await.unwrap();
    assert_eq!(h.fake.app_only_issued(), 2);

    // The merchant opens the app: a real offline token replaces the fallback.
    let token = mint_session_token(SHOP, "42", h.clock.now(), 60);
    let claims = h.manager.config().session_token_verifier().verify(&token, h.clock.now()).unwrap();
    let installed = h.manager.ensure_installed(&claims, &token).await.unwrap();
    assert!(installed.token.refresh_token.is_some());
    assert!(!h.manager.is_app_only(&shop));

    // Uninstalled shops never get one.
    h.manager.forget(&shop).await.unwrap();
    assert!(matches!(h.manager.fresh_offline(&shop).await, Err(TokenError::NotInstalled(_))));
}

#[tokio::test]
async fn revoked_legacy_token_falls_back_to_application_only_tokens() {
    let (h, _key) = harness_with_app_key().await;
    let shop = ShopDomain::parse(SHOP).unwrap();
    let legacy = h.fake.seed_legacy_token(SHOP);
    let token = shopkit_core::OfflineToken {
        access_token: shopkit_core::Secret::new(legacy),
        access_expires_at: None,
        refresh_token: None,
        refresh_expires_at: None,
        scopes: "read_products".into(),
        version: 0,
    };
    h.manager.store().save_offline(&shop, &token, None).await.unwrap();
    // Shopify moved on (a migration whose result was lost): the stored legacy token is
    // revoked and cannot be exchanged any more.
    h.fake.seed_legacy_token(SHOP);
    h.admin(SHOP).graphql("{ shop { id } }").send().await.unwrap();
    assert!(h.manager.is_app_only(&shop));
}

#[tokio::test]
async fn without_an_app_key_a_dead_refresh_token_needs_the_merchant() {
    let h = harness().await;
    let shop = ShopDomain::parse(SHOP).unwrap();
    h.install(SHOP).await;
    h.fake.revoke_refresh_token(SHOP);
    h.clock.advance(2 * 3600);
    assert!(matches!(h.manager.fresh_offline(&shop).await, Err(TokenError::ReauthorizationRequired(_))));
}

#[tokio::test]
async fn remove_script_tags_deletes_every_page() {
    use std::sync::Mutex;
    let h = harness().await;
    h.install(SHOP).await;
    let deleted: Arc<Mutex<Vec<String>>> = Arc::default();
    let seen = deleted.clone();
    h.fake.respond_with(move |_, body| {
        let query = body["query"].as_str().unwrap_or_default();
        if query.contains("scriptTagDelete") {
            let id = body["variables"]["id"].as_str().unwrap_or_default().to_owned();
            seen.lock().unwrap().push(id.clone());
            json!({ "scriptTagDelete": { "deletedScriptTagId": id, "userErrors": [] } })
        } else if body["variables"]["after"].is_null() {
            json!({ "scriptTags": { "nodes": [{ "id": "gid://shopify/ScriptTag/1" }, { "id": "gid://shopify/ScriptTag/2" }],
                "pageInfo": { "hasNextPage": true, "endCursor": "c1" } } })
        } else {
            json!({ "scriptTags": { "nodes": [{ "id": "gid://shopify/ScriptTag/3" }],
                "pageInfo": { "hasNextPage": false, "endCursor": null } } })
        }
    });
    let removed = shopkit_core::webhooks::remove_script_tags(&h.admin(SHOP)).await.unwrap();
    assert_eq!(removed, 3);
    assert_eq!(deleted.lock().unwrap().len(), 3);
}
