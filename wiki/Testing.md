# Testing

`shopkit-testing` gives you a fake Shopify and signing helpers, so tests never touch a real store.

```toml
[dev-dependencies]
shopkit-testing = "0.1"
```

## A test application

```rust
use laravel::foundation::ApplicationBuilder;
use laravel::testing::prelude::*;
use shopkit::ShopKitServiceProvider;
use shopkit_testing::{CLIENT_ID, CLIENT_SECRET, FakeShopify, mint_session_token};

fn configure(fake: &FakeShopify) -> ApplicationBuilder {
    crate::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_envs([
            ("SHOPIFY_API_KEY", CLIENT_ID),
            ("SHOPIFY_API_SECRET", CLIENT_SECRET),
            ("SHOPIFY_APP_URL", "https://app.example"),
            ("SHOPKIT_SHOP_BASE_OVERRIDE", fake.base_url().as_str()),
        ])
        .refresh_database()
}

#[laravel::test]
async fn products_are_listed() {
    let fake = FakeShopify::start().await;
    fake.respond_with(|_shop, _body| serde_json::json!({ "products": { "nodes": [] } }));
    let app = configure(&fake).create();

    let token = app.scope(async || {
        mint_session_token("cool.myshopify.com", "1", laravel::now().timestamp().as_second(), 60)
    }).await;

    app.get("/api/products").token(&token).await.assert_ok();
    assert_eq!(fake.exchanges(), 1); // the first request installed the shop
}
```

`SHOPKIT_SHOP_BASE_OVERRIDE` sends every Shopify call to the fake server.

## `FakeShopify`

| Method | Purpose |
| --- | --- |
| `start()` | Start on a random local port |
| `base_url()` / `app_config()` | Point ShopKit at it |
| `respond_with(|shop, body| data)` | Answer GraphQL with your `data` |
| `respond_rest_with(|call| (status, body, link))` | Answer REST calls |
| `rest_calls()` / `last_variables()` | Inspect what your code sent |
| `exchanges()` / `refreshes()` / `graphql_calls()` | Counters |
| `throttle_next(n)` | Make the next `n` GraphQL calls `THROTTLED` |
| `revoke_access_token(shop)` | Make the next call get `401` |
| `seed_legacy_token(shop)` | Create a legacy token, for migration tests |
| `set_refresh_delay(d)` | Widen race windows |

The fake checks client credentials and access tokens like Shopify does, accepts each refresh token once, and refuses stale session tokens (`"stale"`).

## Signing helpers

| Helper | Builds |
| --- | --- |
| `mint_session_token(shop, user, now, ttl)` | A session token, as App Bridge sends |
| `mint_session_token_with(client_id, secret, ..)` | One for other credentials (forged-token tests) |
| `signed_webhook(topic, shop, id, &body)` | Headers and raw body of a webhook |
| `signed_proxy_query(shop, timestamp, extra)` | An app proxy query string |
| `signed_oauth_query(shop, timestamp, extra)` | An install callback query string |
| `mint_extension_token(shop, customer_gid, now, ttl)` | A checkout or customer account extension token |
| `mint_pos_token(shop, user, now, ttl)` | A POS extension token |
| `signed_flow_action(shop, handle, run_id, &properties)` | Headers and body of a Flow action request |

`SECOND_CLIENT_ID` and `SECOND_CLIENT_SECRET` are a second app the fake also accepts, for testing `SHOPKIT_SHOP_APPS`.

## Time

Laravel's test clock drives token expiry, so `app.travel(..)` moves ShopKit's clock too. Read the current time with `laravel::now()` inside `app.scope(..)`.

## Without Laravel

`shopkit-core` tests can use `ManualClock` and `MemoryTokenStore` with `FakeShopify::app_config()`; see `crates/shopkit-core/tests/` in this repository for examples.

---
<sub>This page is generated from [`docs/testing.md`](https://github.com/Dev-Waheed/laravel-shopkit/blob/main/docs/testing.md). Edit it there.</sub>
