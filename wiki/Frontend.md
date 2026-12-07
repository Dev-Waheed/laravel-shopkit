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

`page.app_bridge_head()` returns the meta tag (with the right client ID for the shop, HTML-escaped) and the App Bridge script. `shopkit::POLARIS_SCRIPT` is the `polaris-2.js` tag:

```rust
use laravel::prelude::*;
use shopkit::EmbeddedPage;

pub async fn app_home(page: EmbeddedPage) -> laravel::Result<Html<String>> {
    let head = page.app_bridge_head().await?;
    Ok(Html(format!(
        r#"<!DOCTYPE html><html><head><meta charset="utf-8">
{head}
{polaris}
</head><body><s-page heading="Dashboard"><s-paragraph id="status">Loading…</s-paragraph></s-page>
<script type="module" src="/app.js"></script></body></html>"#,
        polaris = shopkit::POLARIS_SCRIPT,
    )))
}
```

Outside a handler with an `EmbeddedPage`, `shopkit::app_bridge_head(api_key)` builds the same tags from a client ID you pass. ShopKit's bounce page and the starter welcome page use it too.

### Inertia and React

With Laravel Rust's Inertia stack, put the tags first in the `<head>` of your root view (`resources/views/app.html`), before Vite's tags:

```html
<head>
    <meta charset="utf-8">
    <meta name="shopify-api-key" content="{{ shopify_api_key }}">
    <script src="https://cdn.shopify.com/shopifycloud/app-bridge.js"></script>
    <script src="https://cdn.shopify.com/shopifycloud/polaris-2.js"></script>
    {{ vite_react_refresh() }}
    {{ vite("resources/js/app.tsx", "resources/js/pages/" ~ page.component ~ ".tsx") }}
    {{ inertia_head }}
</head>
```

Pass the client ID from the handler that renders the page (the template escapes it):

```rust
pub async fn dashboard(page: EmbeddedPage, shopkit: Inject<ShopKit>) -> impl IntoResponse {
    let api_key = shopkit.app_config().client_id_for(page.shop.shop()).to_owned();
    inertia::render("Dashboard", ()).with_view_data("shopify_api_key", api_key)
}
```

With one app per codebase you can instead share `shopify_api_key` with every view in `with_views` in `src/app.rs`.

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
