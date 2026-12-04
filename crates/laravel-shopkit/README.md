# laravel-shopkit

**Shopify app development in Rust, on [Laravel Rust](https://github.com/laravel/rust).** One service provider gives your app session-token auth, expiring offline tokens, verified webhooks with GDPR topics, GraphQL and REST clients, billing, and the backend for admin, checkout, customer account, POS, theme, pixel and Flow extensions.

```rust
use shopkit::{ShopKitServiceProvider, VerifiedShop};

// src/app.rs
providers.add(ShopKitServiceProvider::new().on_webhook("orders/create", async |event| Ok(())));

// a route
pub async fn products(shop: VerifiedShop) -> laravel::Result<Json<serde_json::Value>> {
    let data = shop.admin().graphql("{ products(first: 10) { nodes { title } } }").send().await
        .map_err(|e| laravel::abort_with(502, e.to_string()))?;
    Ok(Json(data.data))
}
```

- Guides: https://github.com/Dev-Waheed/laravel-shopkit/tree/main/docs
- Wiki: https://github.com/Dev-Waheed/laravel-shopkit/wiki
- Security model: https://github.com/Dev-Waheed/laravel-shopkit/blob/main/docs/security.md

Features: `legacy-billing` (Billing API flows), `sqlite` / `postgres` / `mysql` (database driver, if your app does not enable one).

Not affiliated with Shopify Inc. or Laravel Holdings Inc. MIT licensed.
