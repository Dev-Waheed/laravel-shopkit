---
name: shopkit
description: Use when building or changing a Shopify-compatible embedded app on Laravel Rust with the laravel-shopkit crate - routes that call the Admin API, webhooks, app proxy, plan checks, or token migration.
---

# Building with ShopKit

## Invariants (never break these)

- Never read the shop from a query parameter, header, body or route parameter. Take it from `VerifiedShop`, `EmbeddedPage`, `AppProxy`, a `WebhookEvent`, or your own database.
- API routes the embedded frontend calls take `shop: VerifiedShop`. The HTML route takes `page: EmbeddedPage`. App proxy routes take `request: AppProxy`.
- Admin API calls go through `shop.admin().graphql(query).variables(json!(..)).send().await`. In jobs use `laravel::resolve::<shopkit::ShopKit>().await?.admin_for_installed(&shop)`.
- Do not log tokens or put them in URLs. Tokens are `Secret` values; keep them that way.
- Slow work belongs in `ShopKitServiceProvider::on_webhook` handlers (already queued) or your own jobs. The webhook endpoint must answer fast.

## Recipes

Webhook handler:

```rust
ShopKitServiceProvider::new().on_webhook("products/update", async |event| {
    let id = event.payload["admin_graphql_api_id"].as_str().unwrap_or_default().to_owned();
    // update your copy of the product...
    Ok(())
})
```

Plan gate on an API route:

```rust
use shopkit::billing::{PlanResponse, require_plan};

pub async fn export(shop: VerifiedShop) -> Result<Json<Value>, Response> {
    require_plan(&shop, &["Pro"], PlanResponse::Json).await?;
    // ...
}
```

The frontend opens the `plan_url` from a `402` response with `open(url, "_top")`.

## Checks

- `cargo run -- shopkit:doctor` after changing `.env` or `shopify.app.toml`.
- `cargo run -- shopkit:migrate-tokens --dry-run` to list shops still on legacy tokens.
- Tests: use `shopkit_testing::FakeShopify` and `mint_session_token`; set `SHOPKIT_SHOP_BASE_OVERRIDE` to the fake's URL.
