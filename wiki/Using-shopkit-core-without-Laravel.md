# Using shopkit-core without Laravel

`shopkit-core` has no web framework in it. Use it from Axum, Actix, Loco, or a worker process, and wire the pieces into your own routes.

```toml
[dependencies]
shopkit-core = "0.1"
```

## The pieces

| You need | `shopkit-core` gives you |
| --- | --- |
| App settings | `AppConfig::new(client_id, client_secret, app_url)` |
| Verify App Bridge / admin tokens | `config.verify_session_token(token, now)` |
| Verify checkout, customer account, POS tokens | `config.verify_extension_token(token, now)` |
| Token exchange, refresh, migration | `TokenManager` |
| Token storage | The `TokenStore` trait (`MemoryTokenStore` for prototypes) |
| GraphQL and REST | `AdminClient::for_established_shop(shop, manager, http, throttle)` |
| Webhooks | `WebhookHeaders::read`, `verify_delivery`, the `ReceiptStore` trait |
| App proxy and OAuth signatures | `signatures::verify_app_proxy`, `signatures::verify_oauth_query` |
| Billing | `billing::check_plan`, `billing::legacy::*` |
| Extensions | `extensions::*` |

## A complete Axum app

The repository has a runnable example, [`crates/shopkit-core/examples/axum_app.rs`](https://github.com/Dev-Waheed/laravel-shopkit/blob/main/crates/shopkit-core/examples/axum_app.rs). In short:

```rust
let config = AppConfig::new(key, secret, app_url.parse()?);
let manager = TokenManager::new(
    Arc::new(config),
    Arc::new(MemoryTokenStore::new()),   // replace with a database-backed store
    TokenClient::new(http.clone()),
    Arc::new(SystemClock),
);

// In a handler:
let claims = manager.config().verify_session_token(token, SystemClock.now())?;
manager.ensure_installed(&claims, token).await?;           // token exchange on first use
let admin = AdminClient::for_established_shop(claims.shop.clone(), manager.clone(), http, throttle);
let data = admin.graphql("{ shop { name } }").send().await?;
```

```shell
SHOPIFY_API_KEY=... SHOPIFY_API_SECRET=... SHOPIFY_APP_URL=https://... \
  cargo run -p shopkit-core --example axum_app
```

## Writing a token store

Implement five methods. Two rules matter:

1. **Encrypt tokens at rest.**
2. **Make `save_offline` with `Some(expected_version)` a real compare-and-swap**, such as `UPDATE … WHERE shop = ? AND version = ?`, and return `SaveOutcome::Conflict` when no row changed. This is what keeps two servers from overwriting each other's refresh.

```rust
#[async_trait::async_trait]
impl TokenStore for PostgresStore {
    async fn offline(&self, shop: &ShopDomain) -> Result<Option<OfflineToken>, StoreError> { /* … */ }
    async fn save_offline(&self, shop: &ShopDomain, token: &OfflineToken, expected: Option<i64>)
        -> Result<SaveOutcome, StoreError> { /* … */ }
    async fn online(&self, shop: &ShopDomain, user_id: &str) -> Result<Option<OnlineToken>, StoreError> { /* … */ }
    async fn save_online(&self, shop: &ShopDomain, token: &OnlineToken) -> Result<(), StoreError> { /* … */ }
    async fn forget_shop(&self, shop: &ShopDomain) -> Result<(), StoreError> { /* … */ }
}
```

`laravel-shopkit`'s `DatabaseTokenStore` is a working reference.

## What you do yourself

Without `laravel-shopkit` you handle: routing, the bounce page for embedded page loads, the `frame-ancestors` header, CORS for extensions, queueing webhook work, and migrations for your token tables. The Laravel integration's source is a good guide to each.

---
<sub>This page is generated from [`docs/core-without-laravel.md`](https://github.com/Dev-Waheed/laravel-shopkit/blob/main/docs/core-without-laravel.md). Edit it there.</sub>
