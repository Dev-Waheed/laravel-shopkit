# Architecture

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/Dev-Waheed/laravel-shopkit/main/assets/architecture-dark.png">
  <img src="https://raw.githubusercontent.com/Dev-Waheed/laravel-shopkit/main/assets/architecture.png" alt="How ShopKit fits together">
</picture>

## The three crates

| Crate | Depends on | Holds |
| --- | --- | --- |
| `shopkit-core` | `reqwest`, `hmac`, `serde` | Everything that talks to Shopify or checks Shopify's signatures: shop domains, session and extension tokens, token exchange and refresh, the token manager, GraphQL and REST clients, webhook verification, billing, extension helpers. No web framework. |
| `laravel-shopkit` (library `shopkit`) | `shopkit-core`, `laravel-rust` | The Laravel Rust integration: service provider, configuration, extractors, routes, middleware, database stores, migrations, queued jobs, commands and hooks. |
| `shopkit-testing` | `shopkit-core`, `axum` | `FakeShopify` and signing helpers for tests. |

Keeping the Shopify logic in `shopkit-core` means it can be tested without a framework, reused from Axum or Actix ([Using shopkit-core without Laravel](Using-shopkit-core-without-Laravel)), and survives breaking changes in Laravel Rust's beta.

## Design rules

1. **The shop comes from a signature.** `ShopDomain` can only be built by a validating parser, and every extractor takes the shop from something Shopify signed: a session token's `dest`, a webhook, an app proxy query, a Flow request. A request that names a different shop is refused with `403`.
2. **Clients are bound to shops.** An `AdminClient` is made from an established shop, never from request input, so code cannot accidentally use one store's token for another.
3. **Tokens are secrets.** Tokens and client secrets are `Secret` values whose `Debug` and `Display` print `[redacted]`. They are encrypted at rest and never put in URLs or error messages.
4. **One refresh per shop.** Shopify retires the old token on every refresh, so refreshes are serialised per shop in a process and compare-and-swap across servers.
5. **Fail open where Shopify already said yes.** Hooks after an install or an approved charge log their errors instead of undoing what the merchant approved. Automatic token migration falls back to the legacy token.
6. **Answer Shopify fast.** Webhooks are verified, deduplicated and queued, and answered within seconds.

## A request, end to end

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/Dev-Waheed/laravel-shopkit/main/assets/auth-flow-dark.png">
  <img src="https://raw.githubusercontent.com/Dev-Waheed/laravel-shopkit/main/assets/auth-flow.png" alt="Embedded app: first load and API calls">
</picture>

1. Shopify loads your app URL in the admin iframe with a signed `id_token`.
2. `EmbeddedPage` verifies it. If the shop has no token, `TokenManager` runs a token exchange and stores an expiring offline token (encrypted, version 1). Install hooks, webhook registration, script tags and the web pixel run once.
3. Your page loads App Bridge, which signs every `fetch` with a fresh session token.
4. `VerifiedShop` verifies that token, refreshes the shop's access token if it expires within five minutes, and hands you an `AdminClient`.
5. The client sends GraphQL, waits when the shop's cost bucket is low, retries throttling and server errors, and refreshes once on `401`.

## Where state lives

| State | Where | Notes |
| --- | --- | --- |
| Offline and online tokens | `shopkit_offline_tokens`, `shopkit_online_tokens` | Encrypted with `APP_KEY` |
| Shop status, grandfathering | `shopkit_shops` | |
| Webhook receipts | `shopkit_webhook_receipts` | Unique index on the webhook ID |
| Charges | `shopkit_subscriptions` | From billing returns and `app_subscriptions/update` |
| Refresh locks | Memory, per process | Plus compare-and-swap in the database |
| GraphQL throttle state | Memory, per process | Each server backs off on its own |
| Hooks, plans, per-shop apps | The `ShopKit` singleton | Built once at boot |

## Extension points

| You want to | Use |
| --- | --- |
| Store tokens elsewhere | Implement `shopkit_core::TokenStore` |
| Record receipts elsewhere | Implement `shopkit_core::webhooks::ReceiptStore` |
| Replace a built-in route | `SHOPKIT_DISABLED_ROUTES`, then mount the public handler or your own |
| React to events | Hooks on the provider ([Hooks](Hooks)) |
| Change the install page | `.login_page(|action| html)` |
| Use another framework | `shopkit-core` directly |

---
<sub>This page is generated from [`docs/architecture.md`](https://github.com/Dev-Waheed/laravel-shopkit/blob/main/docs/architecture.md). Edit it there.</sub>
