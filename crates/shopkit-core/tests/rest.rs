//! REST client tests against the fake Shopify server.

#![allow(clippy::unwrap_used, missing_docs)]

use std::sync::Arc;

use serde_json::json;
use shopkit_core::clock::{Clock as _, ManualClock};
use shopkit_core::oauth::TokenClient;
use shopkit_core::tokens::{MemoryTokenStore, StaticTokenStore};
use shopkit_core::{AdminClient, RestError, Secret, ShopDomain, Throttle, TokenManager};
use shopkit_testing::{FakeShopify, mint_session_token};

const NOW: i64 = 1_800_000_000;
const SHOP: &str = "cool.myshopify.com";

async fn installed() -> (FakeShopify, AdminClient) {
    let fake = FakeShopify::start().await;
    let clock = ManualClock::new(NOW);
    let manager = TokenManager::new(
        Arc::new(fake.app_config()),
        Arc::new(MemoryTokenStore::new()),
        TokenClient::default(),
        Arc::new(clock.clone()),
    );
    let token = mint_session_token(SHOP, "1", NOW, 60);
    let claims = manager.config().session_token_verifier().verify(&token, clock.now()).unwrap();
    manager.ensure_installed(&claims, &token).await.unwrap();
    let admin = AdminClient::for_established_shop(
        ShopDomain::parse(SHOP).unwrap(),
        manager,
        reqwest::Client::new(),
        Throttle::default(),
    );
    (fake, admin)
}

#[tokio::test]
async fn resources_map_to_rest_paths() {
    let (fake, admin) = installed().await;
    fake.respond_rest_with(|call| match (call.method.as_str(), call.path.as_str()) {
        ("GET", "products") => (
            200,
            json!({ "products": [{ "id": 1, "title": "Mug" }] }),
            Some(format!(
                r#"<https://{}/admin/api/2026-10/products.json?limit=1&page_info=next123>; rel="next""#,
                call.shop
            )),
        ),
        ("POST", "products") => (201, json!({ "product": { "id": 2, "title": call.body["product"]["title"] } }), None),
        ("GET", "products/count") => (200, json!({ "count": 7 }), None),
        ("GET", "customers/search") => (200, json!({ "customers": [{ "email": call.query["query"] }] }), None),
        ("DELETE", "webhooks/5") => (200, json!({}), None),
        ("GET", "shop") => (200, json!({ "shop": { "name": "Cool" } }), None),
        _ => (404, json!({ "errors": "Not Found" }), None),
    });

    let rest = admin.rest();
    let page = rest.products().list(1, json!({ "vendor": "Acme" })).await.unwrap();
    assert_eq!(page.items[0]["title"], "Mug");
    assert_eq!(page.next_page_info.as_deref(), Some("next123"));
    let call = fake.rest_calls().last().cloned().unwrap();
    assert_eq!(call.query["vendor"], "Acme");
    assert_eq!(call.query["limit"], "1");

    assert_eq!(rest.products().create(json!({ "title": "Cup" })).await.unwrap()["title"], "Cup");
    assert_eq!(rest.products().count(json!({})).await.unwrap(), 7);
    assert_eq!(
        rest.customers().search("email:ada@example.com", 10).await.unwrap()[0]["email"],
        "email:ada@example.com"
    );
    rest.webhooks().delete(5).await.unwrap();
    assert_eq!(rest.shop().await.unwrap()["name"], "Cool");

    let missing = rest.orders().get(99).await.unwrap_err();
    assert_eq!(missing.status(), Some(404));
    assert!(missing.to_string().contains("Not Found"));
}

#[tokio::test]
async fn validation_errors_are_flattened() {
    let (fake, admin) = installed().await;
    fake.respond_rest_with(|_| (422, json!({ "errors": { "title": ["can't be blank"] } }), None));
    let error = admin.rest().products().create(json!({})).await.unwrap_err();
    assert!(matches!(&error, RestError::Api { status: 422, message } if message == "title: can't be blank"));
}

#[tokio::test]
async fn rest_401_refreshes_once() {
    let (fake, admin) = installed().await;
    fake.revoke_access_token(SHOP);
    fake.respond_rest_with(|_| (200, json!({ "shop": { "name": "Cool" } }), None));
    assert_eq!(admin.rest().shop().await.unwrap()["name"], "Cool");
    assert_eq!(fake.refreshes(), 1);
}

#[tokio::test]
async fn bad_paths_never_leave_the_admin_api() {
    let (_fake, admin) = installed().await;
    for path in ["../oauth/access_token", "//evil.com/x", "products?x=1"] {
        assert!(matches!(admin.rest().get(path, json!({})).await, Err(RestError::InvalidPath(_))), "{path}");
    }
}

/// Custom (single-store) apps: a fixed Admin API token, never refreshed.
#[tokio::test]
async fn static_tokens_serve_custom_apps() {
    let fake = FakeShopify::start().await;
    let legacy = fake.seed_legacy_token(SHOP);
    let store = StaticTokenStore::new(Arc::new(MemoryTokenStore::new()))
        .with_token(ShopDomain::normalize("cool").unwrap(), Secret::new(legacy));
    let manager = TokenManager::new(
        Arc::new(fake.app_config()),
        Arc::new(store),
        TokenClient::default(),
        Arc::new(ManualClock::new(NOW)),
    );
    let admin = AdminClient::for_established_shop(
        ShopDomain::parse(SHOP).unwrap(),
        manager,
        reqwest::Client::new(),
        Throttle::default(),
    );
    let response = admin.graphql("{ shop { id } }").send().await.unwrap();
    assert_eq!(response.data["shop"]["myshopifyDomain"], SHOP);
    assert_eq!(fake.refreshes(), 0);
}

#[tokio::test]
async fn app_metafields_are_set_on_the_installation() {
    use shopkit_core::extensions::{AppMetafield, set_app_metafields};

    let (fake, admin) = installed().await;
    fake.respond_with(|_, body| {
        let query = body["query"].as_str().unwrap_or_default();
        if query.contains("currentAppInstallation") {
            json!({ "currentAppInstallation": { "id": "gid://shopify/AppInstallation/5" } })
        } else {
            json!({ "metafieldsSet": { "metafields": [{ "id": "1" }], "userErrors": [] } })
        }
    });
    let fields = [AppMetafield {
        namespace: "settings".into(),
        key: "badge_color".into(),
        kind: "single_line_text_field".into(),
        value: "#ff0000".into(),
    }];
    set_app_metafields(&admin, &fields).await.unwrap();
    let vars = fake.last_variables().unwrap();
    assert_eq!(vars["metafields"][0]["ownerId"], "gid://shopify/AppInstallation/5");
    assert_eq!(vars["metafields"][0]["key"], "badge_color");
}
