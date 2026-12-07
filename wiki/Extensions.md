# Extensions

Extensions run inside Shopify: in the admin, in checkout, in customer accounts, on the storefront, on POS, or in Shopify's own runtime. You build and deploy them with the Shopify CLI next to your Laravel Rust app. ShopKit covers the server side of every type: authenticating their requests, answering CORS, and the Admin API calls that turn them on for each shop.

```shell
shopify app generate extension    # pick a type and template
shopify app dev                   # runs your app and previews extensions
shopify app deploy                # ships extensions with an app version
```

## Overview

| Extension | Runs in | Talks to your backend by | ShopKit side |
| --- | --- | --- | --- |
| [App Bridge (embedded app)](#app-bridge-and-the-embedded-app) | Admin iframe | `fetch` with a session token | `EmbeddedPage`, `VerifiedShop` |
| [Admin UI extensions](#admin-ui-extensions) (actions, blocks, print actions) | Admin | `fetch` to your app URL; the token is added for you | `VerifiedShop` + CORS |
| [Checkout UI extensions](#checkout-ui-extensions) | Checkout, thank-you page | `fetch` with `sessionToken.get()` | `ExtensionRequest` + CORS |
| [Customer account UI extensions](#customer-account-ui-extensions) | Customer accounts | `fetch` with `sessionToken.get()` | `ExtensionRequest` + CORS |
| [POS UI extensions](#pos-ui-extensions) | Shopify POS | `fetch` with `shopify.session.getSessionToken()` | `ExtensionRequest` + CORS |
| [Theme app extensions](#theme-app-extensions) (app blocks, app embeds) | Online store | The app proxy | `AppProxy`, embed links and status |
| [Web pixels](#web-pixels) | Storefront and checkout sandbox | Your own analytics endpoint | `register_web_pixel`, `upsert_web_pixel` |
| [Shopify Flow](#shopify-flow) (actions, triggers) | Shopify Flow | Signed POST to your action URL | `FlowAction`, `flow_trigger` |
| [Shopify Functions](#shopify-functions) | Shopify's runtime | — | `list_functions`, `create_automatic_discount` |
| [Script tags](#script-tags-removed) (removed) | — | — | `shopkit:remove-script-tags` |

## CORS for UI extensions

Admin, checkout, customer account and POS UI extensions are served from `https://extensions.shopifycdn.com`, so their requests to your app are cross-origin. ShopKit answers the CORS preflight and adds `Access-Control-Allow-Origin` for that origin on every `/api/*` route. Nothing to set up.

| Variable | Default |
| --- | --- |
| `SHOPKIT_EXTENSION_CORS` | `true` |
| `SHOPKIT_CORS_ORIGINS` | `https://extensions.shopifycdn.com` |

Other origins get no CORS headers from ShopKit. Keep extension endpoints under `/api` (the `api` group has no CSRF or session middleware).

## App Bridge and the embedded app

App Bridge connects your embedded app to the admin: title bar, navigation menu, toasts, modals, the resource picker, the save bar, and session tokens. Load it as described in [Frontend](Frontend); ShopKit's `EmbeddedPage` and `VerifiedShop` do the server side.

```js
shopify.toast.show("Saved");
const selected = await shopify.resourcePicker({ type: "product", multiple: true });
const token = await shopify.idToken();
```

```html
<ui-title-bar title="Dashboard">
  <button variant="primary" onclick="save()">Save</button>
</ui-title-bar>
<ui-nav-menu>
  <a href="/" rel="home">Home</a>
  <a href="/settings">Settings</a>
</ui-nav-menu>
```

## Admin UI extensions

Admin actions, admin blocks and print actions can call your backend. When they `fetch` your app's URL (the full URL, since the extension runs on another origin), Shopify adds the session token itself, and the token is the same kind App Bridge uses, so protect the route with `VerifiedShop`:

```rust
// src/routes/api.rs
route.get("/issues/{product}", issues);

pub async fn issues(shop: VerifiedShop, Params(product): Params<String>) -> laravel::Result<Json<Value>> {
    // shop.admin() works here too
}
```

```js
// extensions/issue-tracker/src/ActionExtension.jsx
const response = await fetch(`https://your-app.example/api/issues/${productId}`); // your app URL
```

## Checkout UI extensions

Enable `network_access` in the extension's `shopify.extension.toml`:

```toml
[extensions.capabilities]
network_access = true
```

Send the session token:

```js
const token = await shopify.sessionToken.get();
const response = await fetch("https://your-app.example/api/loyalty", {
  headers: { Authorization: `Bearer ${token}` },
});
```

Verify it with `ExtensionRequest`:

```rust
use shopkit::ExtensionRequest;

pub async fn loyalty(request: ExtensionRequest) -> laravel::Result<Json<Value>> {
    let shop = request.shop();                    // from the signed `dest` claim
    let customer = request.customer_id();         // gid://shopify/Customer/…, when logged in
    let admin = request.admin().await?;           // the shop's Admin API client
    // ...
}
```

Checkout tokens differ from admin tokens: the shop is a bare host in `dest`, there is usually no `iss`, they last about five minutes, and `sub` is the customer's GID only when the buyer is logged in and your app may read customers. `ExtensionRequest` checks the signature, expiry, audience and shop, and also accepts admin tokens. A session token proves the claims, not the rest of the request, so validate inputs as usual.

## Customer account UI extensions

Same as checkout: `shopify.sessionToken.get()`, `Authorization: Bearer`, and `ExtensionRequest` on the server. Use `request.customer_id()` to scope data to the signed-in customer.

## POS UI extensions

POS extensions get their token from the Session API:

```js
const token = await shopify.session.getSessionToken();
if (!token) {
  // The logged-in user lacks app permissions; ask them to sign in with an account that has them.
}
const response = await fetch("https://your-app.example/api/pos/loyalty", {
  headers: { Authorization: `Bearer ${token}` },
});
```

The token is a Shopify OpenID Connect ID token, the same kind admin tokens are: `iss` and `dest` are the shop's `https://` URLs and `sub` is the user's ID. Verify it with `ExtensionRequest`:

```rust
pub async fn loyalty(request: ExtensionRequest) -> laravel::Result<Json<Value>> {
    assert!(request.is_staff_token());          // true for POS and admin tokens
    let user = request.user_id();                // the account logged into POS
    let admin = request.admin().await?;          // the shop's offline-token client
    // ...
}
```

Two things to know:

- The token belongs to the **account logged into POS**, not the staff member pinned in at the register. Use `shopify.session.currentSession` (and `staffMember`) in the extension for the pinned staff member, and send that ID along as ordinary data if you need it.
- `getSessionToken()` returns `undefined` when that account lacks app permissions. Code that sends `Bearer undefined` gets a `401` from ShopKit whose message says so, instead of a generic signature error.

`VerifiedShop` also accepts POS tokens, but it runs a token exchange for shops that have no offline token yet; `ExtensionRequest` never changes stored tokens, so prefer it for POS routes.

## Theme app extensions

App blocks and app embeds add your features to Online Store 2.0 themes without editing theme code.

**Data:** call your backend through the [app proxy](App-Proxy) so requests come from the store's domain and are signed.

**Turning an app embed on:** link merchants straight to the theme editor:

```rust
let shopkit = laravel::resolve::<shopkit::ShopKit>().await?;
let url = shopkit.enable_app_embed_url(shop.shop(), "app-embed", None);   // blocks/app-embed.liquid
```

**Adding an app block:**

```rust
use shopkit::core::extensions::BlockTarget;

let url = shopkit.add_app_block_url(shop.shop(), "reviews", Some("product"), &BlockTarget::MainSection);
```

Targets: `NewAppsSection`, `MainSection`, `SectionGroup("header" | "footer" | "aside")`, `SectionId(id)`.

**Checking whether the embed is on** (needs `read_themes`):

```rust
use shopkit::core::extensions::{EmbedStatus, app_embed_status};

match app_embed_status(shop.admin(), "app-embed").await? {
    EmbedStatus::Enabled => { /* all good */ }
    EmbedStatus::Disabled | EmbedStatus::NeverEnabled => { /* show the enable link */ }
}
```

From the browser, App Bridge's `app.extensions()` gives the same information without extra scopes.

**Settings for your blocks:** store per-shop settings as app-data metafields, which your Liquid reads as `{{ app.metafields.settings.badge_color }}`:

```rust
use shopkit::core::extensions::{AppMetafield, set_app_metafields};

set_app_metafields(shop.admin(), &[AppMetafield {
    namespace: "settings".into(),
    key: "badge_color".into(),
    kind: "single_line_text_field".into(),
    value: "#ff0000".into(),
}]).await?;
```

Only your app can write these, and theme app extensions can read them without an API call.

## Web pixels

A web pixel subscribes to customer events (page views, add to cart, checkout completed) in a sandbox on the storefront and checkout, and sends them wherever your pixel code says. It must be created on each shop with settings that match its `shopify.extension.toml`. Request the `write_pixels` and `read_customer_events` scopes, then:

```rust
ShopKitServiceProvider::new().register_web_pixel(json!({ "accountID": "123" }))
```

ShopKit creates the pixel right after each install, or updates it if it exists. To change settings later, for example from a settings page:

```rust
shopkit::core::extensions::upsert_web_pixel(shop.admin(), &json!({ "accountID": new_id })).await?;
```

Your pixel's events go to an endpoint you choose. They come from anonymous browsers, so treat that endpoint as public: rate-limit it and validate payloads.

## Shopify Flow

**Actions.** Flow calls your action's runtime URL with a signed POST. Use `FlowAction`:

```rust
use shopkit::FlowAction;

pub async fn tag_order(action: FlowAction) -> laravel::Result<Response> {
    if already_ran(action.run_id()) {
        return Ok(StatusCode::OK.into_response());
    }
    let tag = action.properties()["tag"].as_str().unwrap_or_default();
    let admin = action.admin().await?;   // the shop's client
    // ...
    Ok(StatusCode::OK.into_response())
}
```

`FlowAction` checks `X-Shopify-Hmac-Sha256` over the raw body and parses `shopify_domain`, `action_run_id`, `handle` and `properties`. Answer `200` when done, `202` to have Flow retry later, `429` with `Retry-After` when busy, or `FlowAction::fail("message")` to fail the step with a message the merchant sees. Use the run ID as an idempotency key; Flow may resend.

**Triggers.** Start a workflow from your app:

```rust
shopkit::core::extensions::flow_trigger(admin, "order-risk-found", &json!({ "order_id": id, "score": 87 })).await?;
```

## Shopify Functions

Functions (discounts, delivery and payment customizations, cart and checkout validation, cart transforms) run on Shopify's infrastructure as WebAssembly. Write them in Rust with Shopify's official `shopify_function` crate:

```shell
shopify app generate extension   # choose a Function template, then the Rust flavor
```

They live in `extensions/` next to your app, so one repository holds your server and your functions in the same language. Your backend only connects them to the shop:

```rust
use shopkit::core::extensions::{create_automatic_discount, list_functions};

let functions = list_functions(shop.admin()).await?;
let discount = functions.iter().find(|f| f.title == "Volume discount").unwrap();
create_automatic_discount(shop.admin(), &discount.id, "Buy more, save more", "2026-12-01T00:00:00Z").await?;
```

## Script tags (removed)

Shopify stopped accepting new script tags on October 1, 2026 (`scriptTagCreate` returns an error) and stops running the existing ones on March 1, 2027. Stores that still carry an app's script tags show merchants a warning when they install it. ShopKit therefore no longer creates them.

Move the script to a [theme app extension](#theme-app-extensions) app embed, or to a [web pixel](#web-pixels) if it only collects analytics. Then delete the old tags from every shop:

```shell
cargo run -- shopkit:remove-script-tags                 # every installed shop
cargo run -- shopkit:remove-script-tags --shop cool-store.myshopify.com
```

From code: `shopkit::core::webhooks::remove_script_tags(&admin)`. The REST helper `admin.rest().script_tags()` lists and deletes them.

## Webhooks for extension features

Extensions often pair with webhook topics: `orders/create` for a thank-you page offer, `customers/update` for a loyalty block, `app_subscriptions/update` for a paid extension. Handle them with `on_webhook` as usual; see [Webhooks](Webhooks).

---
<sub>This page is generated from [`docs/extensions.md`](https://github.com/Dev-Waheed/laravel-shopkit/blob/main/docs/extensions.md). Edit it there.</sub>
