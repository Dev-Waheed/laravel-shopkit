# App proxy

An app proxy lets your app serve pages and JSON under the store's own domain, such as `https://store.com/apps/reviews`. Shopify forwards the request to your app and signs the query string.

## Set it up

In `shopify.app.toml`:

```toml
[app_proxy]
url = "https://your-app.example/proxy"
subpath = "reviews"
prefix = "apps"
```

Route it (the `api` group avoids CSRF checks on `POST`):

```rust
use shopkit::AppProxy;

pub async fn reviews(proxy: AppProxy) -> laravel::Result<Json<Value>> {
    let admin = proxy.admin().await?;                  // the shop's client
    let customer = proxy.logged_in_customer_id.clone(); // set when a customer is logged in
    // ...
}
```

## What `AppProxy` checks

1. The `signature` parameter: HMAC-SHA256 over the sorted parameters, compared in constant time.
2. The signed `timestamp` is within `SHOPKIT_SIGNED_MAX_AGE` seconds (300 by default). A signed proxy URL can be copied and replayed, so stale ones are refused with `401`.
3. `shop` is a valid store domain.

## Using the customer

`logged_in_customer_id` tells you who is logged in, but it does not prove they may see a given record. Always check that the customer owns the data they ask for:

```rust
let Some(customer) = &proxy.logged_in_customer_id else { laravel::abort!(401) };
// Look up orders WHERE customer_id = customer AND shop = proxy.shop
```

## Responses

Return JSON for storefront scripts, or a page. To have Shopify render your answer as Liquid inside the store's theme, return `shopkit::liquid(body)`, which sends `Content-Type: application/liquid`:

```rust
pub async fn reviews(proxy: AppProxy) -> Response {
    let count = 12; // your own data for proxy.shop
    shopkit::liquid(format!("<h1>Reviews for {{{{ shop.name }}}}</h1><p>{count} reviews</p>"))
}
```

Liquid in the body runs in the storefront, so escape anything a customer typed before you put it there.

Source: https://shopify.dev/docs/apps/build/online-store/app-proxies

---
<sub>This page is generated from [`docs/app-proxy.md`](https://github.com/Dev-Waheed/laravel-shopkit/blob/main/docs/app-proxy.md). Edit it there.</sub>
