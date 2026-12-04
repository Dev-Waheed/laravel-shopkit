# Routes

ShopKit registers these routes. `<prefix>` is `SHOPKIT_ROUTE_PREFIX` (default `shopkit`). Routes in the `api` group are served under `/api`.

| Method | Path | Group | Handler | Purpose |
| --- | --- | --- | --- | --- |
| `POST` | `/api/<prefix>/webhooks` | api | `routes::receive_webhook` | Every webhook topic |
| `GET` | `/<prefix>/session-token` | web | `routes::session_token_bounce` | Bounce page for fresh session tokens |
| `GET` | `/api/<prefix>/auth` | api | `auth::begin` | Start an authorization code install |
| `GET` | `/api/<prefix>/auth/callback` | api | `auth::callback` | Finish the install |
| `GET` | `/api/<prefix>/billing/subscribe` | api | `billing::routes::subscribe` | Create a legacy charge (`legacy-billing`) |
| `GET` | `/api/<prefix>/billing/return` | api | `billing::routes::finish` | Verify a legacy charge (`legacy-billing`) |
| `POST` | `/api/<prefix>/billing/usage` | api | `billing::routes::usage` | Record a usage charge (`legacy-billing`) |

## Middleware

`routes::allow_admin_framing` is added to the `web` group. It sets `Content-Security-Policy: frame-ancestors` so the Shopify admin can embed your pages. Remove it in `with_middleware` if you set that header yourself.

`routes::extension_cors` is added as global middleware when `SHOPKIT_EXTENSION_CORS` is on. It answers CORS preflights and adds `Access-Control-Allow-Origin` on `/api/*` for Shopify's extension origin only.

## Turning routes off

```dotenv
SHOPKIT_DISABLED_ROUTES=auth,billing
```

Names: `webhooks`, `bounce`, `auth`, `billing`. Use it when you write your own version of a route; the handlers are public, so you can also mount them yourself under other paths.

## Changing the prefix

```dotenv
SHOPKIT_ROUTE_PREFIX=shopify
```

The webhook URL becomes `/api/shopify/webhooks`. Update `shopify.app.toml` to match (`shopkit:doctor` prints the new URLs).

## Your own routes

ShopKit does not add routes for your app's pages. Typical routes:

| Route | Extractor |
| --- | --- |
| `GET /` (web) | `EmbeddedPage` |
| `GET/POST /api/...` | `VerifiedShop` or `Subscribed` |
| App proxy URL | `AppProxy` |
| Checkout, customer account, POS extension endpoints | `ExtensionRequest` |
| Admin UI extension endpoints | `VerifiedShop` |
| Flow action runtime URL | `FlowAction` |
| Custom app endpoints | `SingleStore`, plus your own auth |

---
<sub>This page is generated from [`docs/routes.md`](https://github.com/Dev-Waheed/laravel-shopkit/blob/main/docs/routes.md). Edit it there.</sub>
