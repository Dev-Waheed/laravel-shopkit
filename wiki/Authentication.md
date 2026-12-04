# Authentication

ShopKit decides which shop a request belongs to only from something Shopify signed. You never read a shop from the query string or a header yourself.

| Request | Use | The shop comes from |
| --- | --- | --- |
| Your app's HTML page inside the admin | `EmbeddedPage` | The `id_token` Shopify adds to the URL |
| `fetch` calls from your frontend | `VerifiedShop` | The `Authorization: Bearer` session token |
| Paid-only API routes | `Subscribed` | Same as `VerifiedShop`, plus an active plan |
| Storefront requests through the app proxy | `AppProxy` | The signed proxy query |
| Webhooks | `on_webhook` handlers | The signed delivery |
| A custom app's own store | `SingleStore` | Your configuration |

## Embedded apps (recommended)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/Dev-Waheed/laravel-shopkit/main/assets/auth-flow-dark.png">
  <img src="https://raw.githubusercontent.com/Dev-Waheed/laravel-shopkit/main/assets/auth-flow.png" alt="Embedded app: first load and API calls">
</picture>

Shopify recommends managed installation with token exchange for embedded apps, and ShopKit does this by default.

1. The merchant installs the app; Shopify handles consent using the scopes in `shopify.app.toml`.
2. The admin loads your app URL in an iframe with `embedded=1`, `shop`, `host` and a signed `id_token`.
3. `EmbeddedPage` verifies the `id_token`. If this shop has no token yet, it exchanges the session token for an **expiring offline token** and stores it.
4. Your page loads App Bridge. Every `fetch` it makes carries a fresh session token, which `VerifiedShop` verifies.

```rust
use shopkit::{EmbeddedPage, VerifiedShop};

pub async fn home(page: EmbeddedPage) -> Html<String> { /* render the shell */ }

pub async fn settings(shop: VerifiedShop) -> laravel::Result<Json<Value>> {
    let domain = shop.shop();          // ShopDomain, from the token
    let staff = shop.user_id();        // the staff member's ID, if present
    let admin = shop.admin();          // GraphQL and REST client for this shop
    // ...
}
```

### What gets checked

A session token is accepted only when its algorithm is HS256, its signature matches your client secret (or the previous secret during a rotation), it has not expired, it is already valid, its audience is your client ID, and its issuer and destination name the same shop. The token is read from `Authorization: Bearer`, or from `id_token` on `GET` requests only.

If a request also names a shop some other way (`?shop=`, `X-Shop-Domain`, `X-Shopify-Shop-Domain`) and that shop is different, the request is refused with `403`.

### When a token is missing or stale

- `VerifiedShop` answers `401` with `X-Shopify-Retry-Invalid-Session-Request: 1`. App Bridge sees the header, fetches a new session token and retries once.
- `EmbeddedPage` redirects to the bounce page (`/shopkit/session-token`) with `shopify-reload` set to the same URL. The bounce page loads App Bridge, which gets a fresh token and reloads your page with it. The bounce page refuses reload targets outside your app's origin.

This is what prevents the classic "redirect loop" of embedded apps: there are no cookies to lose, and stale tokens are replaced, not bounced around.

### Opened outside the admin

- With `?shop=` but no `embedded=1`, `EmbeddedPage` sends the browser to `https://<shop>/admin/apps/<client id>`, where the app loads embedded.
- With no shop at all, it shows a small install page that asks for the store domain and starts the [install routes](#install-routes-authorization-code-grant).

### Framing

ShopKit adds `Content-Security-Policy: frame-ancestors https://<shop> https://admin.shopify.com;` to responses in the `web` group, so the admin may embed your pages. Modern browsers ignore `X-Frame-Options` when this header is present.

## Install routes (authorization code grant)

For apps that are not embedded, or installs started from your own website, ShopKit provides:

| Route | Purpose |
| --- | --- |
| `GET /api/shopkit/auth?shop=<store>.myshopify.com` | Sends the merchant to Shopify's consent screen |
| `GET /api/shopkit/auth/callback` | Shopify returns here; ShopKit stores the token and opens the app in the admin |

Set `SHOPIFY_SCOPES`, and add the callback URL to `redirect_urls` in `shopify.app.toml` (`shopkit:doctor` prints it).

On the way out, ShopKit sets a random state in an `HttpOnly; Secure; SameSite=Lax` cookie for 10 minutes. On the way back it checks the HMAC and timestamp of the redirect, then the state against the cookie, before exchanging the code. Code installs also get expiring tokens.

## Online (per-user) tokens

Most apps only need the shop's offline token. When you need to act as the staff member, for example to respect their permissions:

```rust
let online = shop.online_token().await?;   // exchanged once, then cached until it expires
```

## Custom (single-store) apps

A custom app made in a store's admin has a fixed Admin API access token and no session tokens. Set:

```dotenv
SHOPIFY_SHOP_DOMAIN=my-store
SHOPIFY_ACCESS_TOKEN=shpat_...
```

Then:

```rust
use shopkit::SingleStore;

pub async fn sync(SingleStore(admin): SingleStore) -> laravel::Result<String> {
    let shop = admin.rest().shop().await.map_err(|e| laravel::abort_with(502, e.to_string()))?;
    Ok(shop["name"].to_string())
}
```

`SingleStore` routes have no Shopify session, so protect them with your own authentication (for example Laravel's `Authenticate` middleware). In jobs and commands, use `laravel::resolve::<ShopKit>().await?.single_store_admin()`.

The configured token is pinned: ShopKit never refreshes or migrates it.

## Extension requests

Checkout, customer account and POS UI extensions send their own session tokens. Use `ExtensionRequest` for those routes; see [Extensions](Extensions#checkout-ui-extensions). Admin UI extensions use the same tokens as App Bridge, so `VerifiedShop` works for them.

## Several custom apps on one codebase

A custom app can only be installed on one store, so agencies often create one custom app per client and run them all from one codebase. Give each store its own credentials:

```dotenv
SHOPKIT_SHOP_APPS=client-one=abc123:secret1;client-two=def456:secret2
```

or in code:

```rust
ShopKitServiceProvider::new().app_for_shop("client-one", "abc123", "secret1")
```

For a listed store, ShopKit verifies session tokens against that app's client ID and secret, exchanges and refreshes tokens with them, and uses that client ID in the bounce page and admin links. When you render your page's `shopify-api-key` tag, use `shopkit.app_config().client_id_for(shop)`. Webhooks and proxy requests signed by any configured app are accepted.

## Using the shop in jobs

A job does not have a request. Store the shop domain in the job and get a client from a trusted value:

```rust
let shopkit = laravel::resolve::<shopkit::ShopKit>().await?;
let shop = shopkit::ShopDomain::parse(&self.shop)?;   // a domain your own code stored
let admin = shopkit.admin_for_installed(&shop);
```

Only pass a shop that came from a verified webhook, your own database or a job you dispatched; never one taken straight from request input.

---
<sub>This page is generated from [`docs/authentication.md`](https://github.com/Dev-Waheed/laravel-shopkit/blob/main/docs/authentication.md). Edit it there.</sub>
