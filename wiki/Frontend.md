# Frontend

Your app's page runs inside the Shopify admin. It needs three tags in `<head>`, in this order: the API key meta tag, App Bridge, then the Polaris web components bundle. Load exactly one Polaris bundle: `polaris-2.js` (current) rather than the legacy `polaris.js`.

Sources: https://shopify.dev/docs/api/app-bridge and https://shopify.dev/docs/apps/build/app-home/polaris2

## The shell

```html
<!DOCTYPE html>
<html>
<head>
  <meta charset="utf-8">
  <meta name="shopify-api-key" content="YOUR_CLIENT_ID">
  <script src="https://cdn.shopify.com/shopifycloud/app-bridge.js"></script>
  <script src="https://cdn.shopify.com/shopifycloud/polaris-2.js"></script>
</head>
<body>
  <s-page heading="Dashboard">
    <s-section>
      <s-paragraph id="status">Loading…</s-paragraph>
    </s-section>
  </s-page>
  <script type="module" src="/app.js"></script>
</body>
</html>
```

## Rendering it from Rust

```rust
use laravel::prelude::*;
use shopkit::{EmbeddedPage, ShopDomain};

pub async fn app_home(page: EmbeddedPage) -> Html<String> {
    Html(render_shell(page.shop.shop()))
}

fn render_shell(shop: &ShopDomain) -> String {
    let api_key = std::env::var("SHOPIFY_API_KEY").unwrap_or_default();
    format!(
        r#"<!DOCTYPE html><html><head><meta charset="utf-8">
<meta name="shopify-api-key" content="{api_key}">
<script src="https://cdn.shopify.com/shopifycloud/app-bridge.js"></script>
<script src="https://cdn.shopify.com/shopifycloud/polaris-2.js"></script>
</head><body><s-page heading="{shop}"><s-paragraph id="status">Loading…</s-paragraph></s-page>
<script type="module" src="/app.js"></script></body></html>"#
    )
}
```

With Laravel Rust's Inertia stack, put the same three tags in your root template instead.

## Calling your API

Send the session token with every request. `shopify.idToken()` returns a fresh one:

```js
// public/app.js
export async function api(path, options = {}) {
  const token = await shopify.idToken();
  const response = await fetch(path, {
    ...options,
    headers: { ...(options.headers || {}), Authorization: `Bearer ${token}` },
  });

  // ShopKit's plan gate: open Shopify's plan page in the top window.
  if (response.status === 402) {
    const { plan_url } = await response.json();
    open(plan_url, "_top");
    return null;
  }
  return response.json();
}

const data = await api("/api/products");
document.getElementById("status").textContent = `${data?.products?.nodes?.length ?? 0} products`;
```

When a token expires, ShopKit answers `401` with `X-Shopify-Retry-Invalid-Session-Request: 1`. App Bridge's `fetch` handling uses that header to retry with a new token.

## Legacy charges

With the `legacy-billing` feature:

```js
const { confirmation_url } = await api("/api/shopkit/billing/subscribe?plan=Pro");
open(confirmation_url, "_top");
```

## Links inside the app

Links between your own pages work normally inside the iframe. To open a Shopify admin page, use App Bridge navigation or `open(url, "_top")`; never put the session token in a URL yourself.

---
<sub>This page is generated from [`docs/frontend.md`](https://github.com/Dev-Waheed/laravel-shopkit/blob/main/docs/frontend.md). Edit it there.</sub>
