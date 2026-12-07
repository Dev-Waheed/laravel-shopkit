//! Storefront tokens and client, granted scopes, subscription cancel, metafields and
//! metaobjects, and the app-key error, against the fake Shopify server.

#![allow(clippy::unwrap_used, missing_docs)]

use std::sync::{Arc, Mutex};

use axum::extract::Path;
use axum::http::HeaderMap;
use serde_json::{Value, json};
use shopkit_core::clock::{Clock as _, ManualClock};
use shopkit_core::metafields::{MetafieldInput, MetafieldKey};
use shopkit_core::oauth::TokenClient;
use shopkit_core::storefront::StorefrontClient;
use shopkit_core::tokens::MemoryTokenStore;
use shopkit_core::{AdminClient, GraphqlError, Secret, ShopDomain, Throttle, TokenError, TokenManager};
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

fn query_of(body: &Value) -> &str {
    body["query"].as_str().unwrap_or_default()
}

fn user_error(message: &str) -> Value {
    json!([{ "field": ["input"], "message": message }])
}

// ---------------------------------------------------------------------------------------
// 1. Storefront API
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn storefront_tokens_are_created_listed_reused_and_deleted() {
    let (fake, admin) = installed().await;
    let tokens = Arc::new(Mutex::new(vec![json!({
        "id": "gid://shopify/StorefrontAccessToken/1",
        "title": "Old",
        "accessToken": "sf-old",
        "createdAt": "2026-01-01T00:00:00Z",
        "accessScopes": [{ "handle": "unauthenticated_read_product_listings" }],
    })]));
    let state = tokens.clone();
    fake.respond_with(move |_, body| {
        let query = query_of(body);
        let mut tokens = state.lock().unwrap();
        if query.contains("storefrontAccessTokenCreate") {
            let title = body["variables"]["input"]["title"].as_str().unwrap().to_owned();
            if title.is_empty() {
                return json!({ "storefrontAccessTokenCreate": {
                    "storefrontAccessToken": null, "userErrors": user_error("Title can't be blank") } });
            }
            let token = json!({
                "id": format!("gid://shopify/StorefrontAccessToken/{}", tokens.len() + 1),
                "title": title,
                "accessToken": "sf-new",
                "createdAt": "2026-12-07T00:00:00Z",
                "accessScopes": [{ "handle": "unauthenticated_read_product_listings" }],
            });
            tokens.push(token.clone());
            json!({ "storefrontAccessTokenCreate": { "storefrontAccessToken": token, "userErrors": [] } })
        } else if query.contains("storefrontAccessTokenDelete") {
            let id = body["variables"]["input"]["id"].as_str().unwrap().to_owned();
            let before = tokens.len();
            tokens.retain(|t| t["id"] != id);
            if tokens.len() == before {
                return json!({ "storefrontAccessTokenDelete": {
                    "deletedStorefrontAccessTokenId": null,
                    "userErrors": user_error("Storefront access token does not exist.") } });
            }
            json!({ "storefrontAccessTokenDelete": { "deletedStorefrontAccessTokenId": id, "userErrors": [] } })
        } else if query.contains("storefrontAccessTokens") {
            json!({ "shop": { "storefrontAccessTokens": { "nodes": tokens.clone() } } })
        } else {
            Value::Null
        }
    });

    let listed = shopkit_core::storefront::list_tokens(&admin).await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].title, "Old");
    assert_eq!(listed[0].access_token.expose(), "sf-old");
    assert!(!format!("{:?}", listed[0]).contains("sf-old"), "the token never shows in Debug");

    let created = shopkit_core::storefront::create_token(&admin, "Headless").await.unwrap();
    assert_eq!(created.access_token.expose(), "sf-new");
    assert_eq!(created.access_scopes, ["unauthenticated_read_product_listings"]);
    assert_eq!(fake.last_variables().unwrap()["input"]["title"], "Headless");

    // `ensure_token` reuses a token with the same title instead of making another.
    let calls = fake.graphql_calls();
    let reused = shopkit_core::storefront::ensure_token(&admin, "Headless").await.unwrap();
    assert_eq!(reused.id, created.id);
    assert_eq!(fake.graphql_calls(), calls + 1, "one list call, no create");
    let fresh = shopkit_core::storefront::ensure_token(&admin, "Other").await.unwrap();
    assert_eq!(fresh.title, "Other");

    let blank = shopkit_core::storefront::create_token(&admin, "").await.unwrap_err();
    assert!(matches!(blank, GraphqlError::Errors(_)));

    shopkit_core::storefront::delete_token(&admin, &created.id).await.unwrap();
    let missing = shopkit_core::storefront::delete_token(&admin, &created.id).await.unwrap_err();
    assert!(matches!(missing, GraphqlError::Errors(e) if e.to_string().contains("does not exist")));
    assert_eq!(tokens.lock().unwrap().len(), 2);
}

type Seen = Arc<Mutex<Vec<(String, HeaderMap, Value)>>>;

/// A stand-in Storefront API: answers with `reply(status)` and records each request.
async fn fake_storefront(status: u16, reply: Value) -> (url::Url, Seen) {
    let seen: Seen = Arc::default();
    let record = seen.clone();
    let app = axum::Router::new().route(
        "/api/{version}/graphql.json",
        axum::routing::post(
            move |Path(version): Path<String>, headers: HeaderMap, axum::Json(body): axum::Json<Value>| {
                let record = record.clone();
                let reply = reply.clone();
                async move {
                    record.lock().unwrap().push((version, headers, body));
                    (axum::http::StatusCode::from_u16(status).unwrap(), axum::Json(reply))
                }
            },
        ),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.ok();
    });
    (url::Url::parse(&format!("http://{address}")).unwrap(), seen)
}

#[tokio::test]
async fn storefront_client_posts_to_the_shop_with_the_storefront_token() {
    let (base, seen) = fake_storefront(200, json!({ "data": { "shop": { "name": "Cool" } } })).await;
    let mut config = shopkit_core::AppConfig::new("id", "secret", url::Url::parse("https://app.example").unwrap());
    config.shop_base_override = Some(base);
    let shop = ShopDomain::parse(SHOP).unwrap();
    let client = StorefrontClient::new(&config, shop, Secret::new("sf-public"), reqwest::Client::new());
    assert!(!format!("{client:?}").contains("sf-public"));

    let response =
        client.graphql("query Shop($n: Int) { shop { name } }").variables(json!({ "n": 1 })).send().await.unwrap();
    assert_eq!(response.data["shop"]["name"], "Cool");

    let seen = seen.lock().unwrap();
    let (version, headers, body) = &seen[0];
    assert_eq!(version, shopkit_core::config::DEFAULT_API_VERSION);
    assert_eq!(headers["x-shopify-storefront-access-token"], "sf-public");
    assert!(headers.get("x-shopify-access-token").is_none(), "never sends the Admin token");
    assert_eq!(headers["x-shopkit-shop"], SHOP);
    assert_eq!(body["variables"]["n"], 1);
}

#[test]
fn storefront_url_is_the_shops_own_domain() {
    let config = shopkit_core::AppConfig::new("id", "secret", url::Url::parse("https://app.example").unwrap());
    let client = StorefrontClient::new(
        &config,
        ShopDomain::parse(SHOP).unwrap(),
        Secret::new("sf-public"),
        reqwest::Client::new(),
    )
    .api_version("2027-01");
    assert_eq!(client.endpoint().as_str(), "https://cool.myshopify.com/api/2027-01/graphql.json");
}

#[tokio::test]
async fn storefront_client_reports_errors() {
    let (base, _) = fake_storefront(200, json!({ "errors": [{ "message": "Field 'nope' doesn't exist" }] })).await;
    let mut config = shopkit_core::AppConfig::new("id", "secret", url::Url::parse("https://app.example").unwrap());
    config.shop_base_override = Some(base);
    let shop = ShopDomain::parse(SHOP).unwrap();
    let client = StorefrontClient::new(&config, shop.clone(), Secret::new("sf"), reqwest::Client::new());
    assert!(matches!(client.graphql("{ nope }").send().await, Err(GraphqlError::Errors(_))));

    let (base, _) = fake_storefront(401, json!({ "errors": "Unauthorized" })).await;
    config.shop_base_override = Some(base);
    let client = StorefrontClient::new(&config, shop.clone(), Secret::new("sf"), reqwest::Client::new());
    assert!(matches!(client.graphql("{ shop { name } }").send().await, Err(GraphqlError::Unauthorized)));

    let (base, _) = fake_storefront(430, json!({})).await;
    config.shop_base_override = Some(base);
    let client = StorefrontClient::new(&config, shop, Secret::new("sf"), reqwest::Client::new());
    assert!(matches!(client.graphql("{ shop { name } }").send().await, Err(GraphqlError::Throttled)));
}

#[tokio::test]
async fn storefront_client_from_an_admin_client_uses_its_settings() {
    let (base, seen) = fake_storefront(200, json!({ "data": {} })).await;
    let fake = FakeShopify::start().await;
    let mut config = fake.app_config();
    config.shop_base_override = Some(base);
    config.api_version = "2026-07".into();
    let manager = TokenManager::new(
        Arc::new(config),
        Arc::new(MemoryTokenStore::new()),
        TokenClient::default(),
        Arc::new(ManualClock::new(NOW)),
    );
    let admin = AdminClient::for_established_shop(
        ShopDomain::parse(SHOP).unwrap(),
        manager,
        reqwest::Client::new(),
        Throttle::default(),
    );
    StorefrontClient::for_admin(&admin, Secret::new("sf")).graphql("{ shop { name } }").send().await.unwrap();
    assert_eq!(seen.lock().unwrap()[0].0, "2026-07");
}

// ---------------------------------------------------------------------------------------
// 2. Granted and optional scopes
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn granted_scopes_and_missing_ones() {
    let (fake, admin) = installed().await;
    fake.respond_with(|_, body| {
        if query_of(body).contains("accessScopes") {
            json!({ "currentAppInstallation": { "accessScopes": [
                { "handle": "write_products" }, { "handle": "read_orders" }
            ] } })
        } else {
            Value::Null
        }
    });
    let granted = shopkit_core::scopes::granted(&admin).await.unwrap();
    assert_eq!(granted, ["write_products", "read_orders"]);

    let missing =
        shopkit_core::scopes::missing(&admin, &["read_products", "read_orders", "write_orders", "read_customers"])
            .await
            .unwrap();
    assert_eq!(missing, ["write_orders", "read_customers"], "write_products covers read_products");
}

#[test]
fn missing_scopes_rules() {
    use shopkit_core::scopes::missing_from;
    let granted = ["write_products".to_owned(), "unauthenticated_write_checkouts".to_owned(), "read_orders".into()];
    assert!(missing_from(&granted, &["read_products", " READ_ORDERS ", ""]).is_empty());
    assert!(missing_from(&granted, &["unauthenticated_read_checkouts"]).is_empty());
    assert_eq!(missing_from(&granted, &["write_orders"]), ["write_orders"], "read does not cover write");
    assert_eq!(missing_from(&granted, &["read_customers", "read_customers"]), ["read_customers"]);
    assert_eq!(
        missing_from(&[], &shopkit_core::scopes::split("read_products, write_orders")),
        ["read_products", "write_orders"]
    );
}

#[tokio::test]
async fn revoking_optional_scopes() {
    let (fake, admin) = installed().await;
    fake.respond_with(|_, body| {
        let scopes: Vec<String> = serde_json::from_value(body["variables"]["scopes"].clone()).unwrap();
        if scopes.iter().any(|s| s == "read_products") {
            return json!({ "appRevokeAccessScopes": { "revoked": null, "userErrors": [
                { "field": ["scopes"], "message": "Cannot revoke required scopes", "code": "CANNOT_REVOKE_REQUIRED_SCOPES" }
            ] } });
        }
        let revoked: Vec<Value> = scopes.iter().map(|s| json!({ "handle": s })).collect();
        json!({ "appRevokeAccessScopes": { "revoked": revoked, "userErrors": [] } })
    });
    let revoked = shopkit_core::scopes::revoke(&admin, &["read_discounts"]).await.unwrap();
    assert_eq!(revoked, ["read_discounts"]);
    let refused = shopkit_core::scopes::revoke(&admin, &["read_products"]).await.unwrap_err();
    assert!(matches!(refused, GraphqlError::Errors(e) if e.to_string().contains("CANNOT_REVOKE_REQUIRED_SCOPES")));
    let calls = fake.graphql_calls();
    assert!(shopkit_core::scopes::revoke(&admin, &[]).await.unwrap().is_empty());
    assert_eq!(fake.graphql_calls(), calls, "nothing to revoke, no call");
}

// ---------------------------------------------------------------------------------------
// 3. Cancelling a subscription
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn cancel_subscription_returns_the_new_status() {
    let (fake, admin) = installed().await;
    fake.respond_with(|_, body| {
        let id = body["variables"]["id"].as_str().unwrap();
        if id.ends_with("/404") {
            return json!({ "appSubscriptionCancel": { "appSubscription": null, "userErrors": [
                { "field": ["id"], "message": "Couldn't find RecurringApplicationCharge" }
            ] } });
        }
        json!({ "appSubscriptionCancel": { "appSubscription": {
            "id": id, "name": "Pro", "status": "CANCELLED", "test": false, "trialDays": 0, "currentPeriodEnd": null
        }, "userErrors": [] } })
    });
    let cancelled =
        shopkit_core::billing::cancel_subscription(&admin, "gid://shopify/AppSubscription/7", true).await.unwrap();
    assert_eq!(cancelled.status, "CANCELLED");
    assert_eq!(cancelled.name, "Pro");
    assert_eq!(fake.last_variables().unwrap(), json!({ "id": "gid://shopify/AppSubscription/7", "prorate": true }));

    // A bare numeric charge ID is accepted too.
    shopkit_core::billing::cancel_subscription(&admin, "7", false).await.unwrap();
    assert_eq!(fake.last_variables().unwrap()["id"], "gid://shopify/AppSubscription/7");
    assert_eq!(fake.last_variables().unwrap()["prorate"], false);

    let missing = shopkit_core::billing::cancel_subscription(&admin, "404", false).await.unwrap_err();
    assert!(matches!(missing, GraphqlError::Errors(e) if e.to_string().contains("Couldn't find")));
}

// ---------------------------------------------------------------------------------------
// 4. Metafields and metaobjects
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn metafields_set_and_delete_for_any_owner() {
    let (fake, admin) = installed().await;
    fake.respond_with(|_, body| {
        let query = query_of(body);
        if query.contains("metafieldsSet") {
            let fields = body["variables"]["metafields"].as_array().unwrap();
            if fields.iter().any(|f| f["type"] == "bogus") {
                return json!({ "metafieldsSet": { "metafields": null, "userErrors": [
                    { "field": ["metafields", "0", "type"], "message": "Type is invalid", "code": "INVALID_TYPE" }
                ] } });
            }
            let set: Vec<Value> = fields
                .iter()
                .enumerate()
                .map(|(i, f)| json!({ "id": format!("gid://shopify/Metafield/{i}"), "namespace": f["namespace"], "key": f["key"] }))
                .collect();
            json!({ "metafieldsSet": { "metafields": set, "userErrors": [] } })
        } else if query.contains("metafieldsDelete") {
            let deleted: Vec<Value> = body["variables"]["metafields"]
                .as_array()
                .unwrap()
                .iter()
                .map(|m| if m["key"] == "gone" { Value::Null } else { m.clone() })
                .collect();
            json!({ "metafieldsDelete": { "deletedMetafields": deleted, "userErrors": [] } })
        } else {
            Value::Null
        }
    });

    let input = MetafieldInput {
        owner_id: "gid://shopify/Product/1".into(),
        namespace: "custom".into(),
        key: "care".into(),
        kind: "multi_line_text_field".into(),
        value: "Hand wash".into(),
    };
    let ids = shopkit_core::metafields::set_metafields(&admin, std::slice::from_ref(&input)).await.unwrap();
    assert_eq!(ids, ["gid://shopify/Metafield/0"]);
    assert_eq!(
        fake.last_variables().unwrap()["metafields"][0],
        json!({ "ownerId": "gid://shopify/Product/1", "namespace": "custom", "key": "care",
                "type": "multi_line_text_field", "value": "Hand wash" })
    );

    let bad = MetafieldInput { kind: "bogus".into(), ..input };
    let error = shopkit_core::metafields::set_metafields(&admin, &[bad]).await.unwrap_err();
    assert!(matches!(error, GraphqlError::Errors(e) if e.to_string().contains("INVALID_TYPE")));

    let calls = fake.graphql_calls();
    assert!(shopkit_core::metafields::set_metafields(&admin, &[]).await.unwrap().is_empty());
    assert_eq!(shopkit_core::metafields::delete_metafields(&admin, &[]).await.unwrap(), 0);
    assert_eq!(fake.graphql_calls(), calls, "empty input sends nothing");

    let key = |k: &str| MetafieldKey {
        owner_id: "gid://shopify/Product/1".into(),
        namespace: "custom".into(),
        key: k.into(),
    };
    let deleted = shopkit_core::metafields::delete_metafields(&admin, &[key("care"), key("gone")]).await.unwrap();
    assert_eq!(deleted, 1, "a metafield that was not there is not counted");
    assert_eq!(
        fake.last_variables().unwrap()["metafields"][1],
        json!({ "ownerId": "gid://shopify/Product/1", "namespace": "custom", "key": "gone" })
    );
}

#[tokio::test]
async fn metaobjects_upsert_and_get_by_handle() {
    let (fake, admin) = installed().await;
    fake.respond_with(|_, body| {
        let query = query_of(body);
        let vars = &body["variables"];
        if query.contains("metaobjectUpsert") {
            if vars["handle"]["type"] == "$app:missing" {
                return json!({ "metaobjectUpsert": { "metaobject": null, "userErrors": [
                    { "field": ["handle", "type"], "message": "No metaobject definition exists", "code": "UNDEFINED_OBJECT_TYPE" }
                ] } });
            }
            json!({ "metaobjectUpsert": { "metaobject": {
                "id": "gid://shopify/Metaobject/9",
                "handle": vars["handle"]["handle"],
                "type": vars["handle"]["type"],
                "fields": vars["metaobject"]["fields"],
            }, "userErrors": [] } })
        } else if query.contains("metaobjectByHandle") {
            if vars["handle"]["handle"] == "nobody" {
                return json!({ "metaobjectByHandle": null });
            }
            json!({ "metaobjectByHandle": {
                "id": "gid://shopify/Metaobject/9", "handle": "jane", "type": "$app:author",
                "fields": [{ "key": "name", "value": "Jane" }, { "key": "bio", "value": null }],
            } })
        } else {
            Value::Null
        }
    });

    let saved =
        shopkit_core::metafields::upsert_metaobject(&admin, "$app:author", "jane", &[("name", "Jane")]).await.unwrap();
    assert_eq!(saved.id, "gid://shopify/Metaobject/9");
    assert_eq!(saved.kind, "$app:author");
    assert_eq!(saved.field("name"), Some("Jane"));
    assert_eq!(
        fake.last_variables().unwrap(),
        json!({ "handle": { "type": "$app:author", "handle": "jane" },
                "metaobject": { "fields": [{ "key": "name", "value": "Jane" }] } })
    );

    let undefined = shopkit_core::metafields::upsert_metaobject(&admin, "$app:missing", "x", &[]).await.unwrap_err();
    assert!(matches!(undefined, GraphqlError::Errors(e) if e.to_string().contains("UNDEFINED_OBJECT_TYPE")));

    let found = shopkit_core::metafields::metaobject_by_handle(&admin, "$app:author", "jane").await.unwrap().unwrap();
    assert_eq!(found.field("name"), Some("Jane"));
    assert_eq!(found.field("bio"), None);
    assert_eq!(found.field("unknown"), None);
    assert!(shopkit_core::metafields::metaobject_by_handle(&admin, "$app:author", "nobody").await.unwrap().is_none());
}

// ---------------------------------------------------------------------------------------
// 5. Application-only tokens without an app key
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn app_only_token_without_an_app_key_names_the_missing_setting() {
    let shop = ShopDomain::parse(SHOP).unwrap();
    let manager = TokenManager::new(
        Arc::new(FakeShopify::start().await.app_config()),
        Arc::new(MemoryTokenStore::new()),
        TokenClient::default(),
        Arc::new(ManualClock::new(NOW)),
    );
    let error = manager.app_only_token(&shop).await.unwrap_err();
    assert!(matches!(error, TokenError::AppKeyMissing), "got {error:?}");
    let message = error.to_string();
    assert!(message.contains("shopkit:app-key") && message.contains("SHOPIFY_APP_KEY_ID"), "{message}");
    assert!(!message.contains("refresh token"), "not a re-authorization problem: {message}");
}

#[tokio::test]
async fn metafields_are_set_in_batches_of_25() {
    let (fake, admin) = installed().await;
    let calls = Arc::new(Mutex::new(Vec::new()));
    let seen = calls.clone();
    fake.respond_with(move |_, body| {
        if !query_of(body).contains("metafieldsSet") {
            return Value::Null;
        }
        let fields = body["variables"]["metafields"].as_array().unwrap();
        seen.lock().unwrap().push(fields.len());
        let set: Vec<Value> = fields
            .iter()
            .map(|f| json!({ "id": format!("gid://shopify/Metafield/{}", f["key"].as_str().unwrap()) }))
            .collect();
        json!({ "metafieldsSet": { "metafields": set, "userErrors": [] } })
    });
    let input: Vec<MetafieldInput> = (0..60)
        .map(|i| MetafieldInput {
            owner_id: "gid://shopify/Product/1".into(),
            namespace: "custom".into(),
            key: format!("k{i}"),
            kind: "single_line_text_field".into(),
            value: "v".into(),
        })
        .collect();
    let ids = shopkit_core::metafields::set_metafields(&admin, &input).await.unwrap();
    assert_eq!(*calls.lock().unwrap(), vec![25, 25, 10]);
    assert_eq!(ids.len(), 60);
    assert_eq!(ids[59], "gid://shopify/Metafield/k59");
}
