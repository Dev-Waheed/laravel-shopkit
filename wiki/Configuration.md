# Configuration

ShopKit reads its settings from the environment when the application starts. In production, a broken setting stops the application from booting with a message naming the problem; elsewhere it logs a warning. Run `cargo run -- shopkit:doctor` to check your settings at any time.

## App credentials

| Variable | Required | Default | Meaning |
| --- | --- | --- | --- |
| `SHOPIFY_API_KEY` | yes | — | The app's client ID |
| `SHOPIFY_API_SECRET` | yes | — | The app's client secret |
| `SHOPIFY_API_SECRET_PREVIOUS` | no | — | The old secret, accepted during a secret rotation |
| `SHOPIFY_APP_KEY_ID` | no | — | Key ID of the app's public key, for [application-only tokens](Tokens#application-only-tokens-recommended) |
| `SHOPIFY_APP_PRIVATE_KEY_PATH` | no | — | File with the app's private key (PEM); `shopkit:app-key` creates it |
| `SHOPIFY_APP_PRIVATE_KEY` | no | — | The private key itself, instead of a file (`\n` for line breaks) |
| `SHOPIFY_APP_URL` | yes | `APP_URL` | The public URL of the app (https) |
| `SHOPIFY_APP_HANDLE` | for billing | — | The app's handle, used for the plan page URL |
| `SHOPIFY_API_VERSION` | no | `2026-10` | Admin API version, such as `2026-10` or `unstable` |
| `SHOPIFY_SCOPES` | for install routes | — | Comma-separated scopes for the authorization code install |
| `SHOPIFY_TIMEOUT` | no | `30` | HTTP timeout for Shopify calls, in seconds |

## Custom (single-store) apps

| Variable | Default | Meaning |
| --- | --- | --- |
| `SHOPIFY_SHOP_DOMAIN` | — | The store: `my-store`, `my-store.myshopify.com` or `https://admin.shopify.com/store/my-store` |
| `SHOPIFY_ACCESS_TOKEN` | — | The Admin API access token created in the store's admin |

When both are set, the `SingleStore` extractor and `ShopKit::single_store_admin()` give you a client for that store. The token is never refreshed or migrated. See [Authentication](Authentication#custom-single-store-apps).

## Tokens

| Variable | Default | Meaning |
| --- | --- | --- |
| `SHOPKIT_REFRESH_SKEW` | `300` | Refresh an access token this many seconds before it expires |
| `SHOPKIT_AUTO_MIGRATE_LEGACY` | `true` | Move a legacy non-expiring token to an expiring one the first time it is used (fails open) |
| `SHOPKIT_RENEWAL_DAYS` | `14` | `shopkit:refresh-tokens` renews refresh tokens that expire within this many days |
| `SHOPKIT_JWT_LEEWAY` | `5` | Clock leeway for session tokens, in seconds (0–10) |

## Requests

| Variable | Default | Meaning |
| --- | --- | --- |
| `SHOPKIT_ROUTE_PREFIX` | `shopkit` | Prefix for ShopKit's routes (`/api/<prefix>/webhooks`, `/<prefix>/session-token`) |
| `SHOPKIT_SIGNED_MAX_AGE` | `300` | Maximum age, in seconds, of signed app proxy and install requests |

## Billing

| Variable | Default | Meaning |
| --- | --- | --- |
| `SHOPKIT_BILLING_ALLOW_TEST` | `false` | Let test subscriptions pass plan checks (development only) |
| `SHOPKIT_BILLING_TEST` | `false` | Create legacy Billing API charges as test charges. Refused in production |
| `SHOPKIT_BILLING_DECLINED_URL` | the app in the admin | Where merchants go after declining a legacy charge |
| `SHOPKIT_FREE_FOR_DEV_STORES` | `false` | Partner development stores pass plan checks |
| `SHOPKIT_FREE_SHOP_PLANS` | — | Store plans that pass plan checks, comma-separated, such as `Staff` |
| `SHOPKIT_BILLING_TRIAL_ONCE` | `true` | One free trial per shop, however often it reinstalls (legacy billing) |
| `SHOPKIT_PLAN_CACHE_TTL` | `60` | Seconds a passed plan check is remembered per shop; `0` turns it off ([Billing](Billing)) |
| `SHOPKIT_TOKEN_STORE` | `database` | Where tokens live: `database`, or `cache` for the Laravel cache such as Redis ([Tokens](Tokens)) |
| `SHOPKIT_TOKEN_CACHE_STORE` | the default store | The cache store for tokens when `SHOPKIT_TOKEN_STORE=cache` |

## Extensions and registration

| Variable | Default | Meaning |
| --- | --- | --- |
| `SHOPKIT_EXTENSION_CORS` | `true` | Answer CORS for UI extensions calling `/api/*` |
| `SHOPKIT_CORS_ORIGINS` | `https://extensions.shopifycdn.com` | Allowed extension origins, comma-separated |
| `SHOPKIT_WEBHOOKS` | — | Topics to subscribe each new install to, comma-separated |
| `SHOPKIT_DISABLED_ROUTES` | — | Built-in routes to leave out: `webhooks`, `bounce`, `auth`, `billing` |

## Several custom apps on one codebase

| Variable | Meaning |
| --- | --- |
| `SHOPKIT_SHOP_APPS` | Per-shop credentials: `store-one=client_id:secret;store-two=client_id:secret` |

Listed shops use their own app's client ID and secret for session tokens, token exchange, refresh and the API key in App Bridge; every other shop uses `SHOPIFY_API_KEY` and `SHOPIFY_API_SECRET`. See [Authentication](Authentication#several-custom-apps-on-one-codebase).

## Testing only

| Variable | Meaning |
| --- | --- |
| `SHOPKIT_SHOP_BASE_OVERRIDE` | Send all Shopify traffic to this URL, such as a `FakeShopify` server. `shopkit:doctor` warns when it is set |

## Overriding settings in code

Every setting lives in the `ShopKitConfig` section, which you can change in `src/app.rs` after the environment is read:

```rust
use shopkit::ShopKitConfig;

Application::configure().with_config(|config, _| {
    config.section_mut::<ShopKitConfig>().api_version = "2026-10".to_owned();
})
```

## Provider options

```rust
ShopKitServiceProvider::new()
    .on_install(handler)            // first token for a shop
    .on_uninstall(handler)          // after app/uninstalled
    .on_login(handler)              // every verified page load
    .on_plan_change(handler)        // billing return or app_subscriptions/update
    .on_webhook("topic", handler)   // any webhook topic, queued
    .register_webhooks(["orders/create"])          // per-shop subscriptions on install
    .on_shop_redact(handler)        // after shop/redact
    .register_web_pixel(json!({ "accountID": "123" }))       // web pixel on install
    .login_page(|action| html)      // your own install page
    .app_for_shop("store", "client_id", "secret")            // per-shop custom apps
    .schedule_token_renewal()       // daily shopkit:refresh-tokens
    .plan(BillingPlan::monthly("Pro", "9.99", "USD"))        // feature `legacy-billing`
    .billing_on_install("Pro")      // feature `legacy-billing`
```

Each option is covered in its guide: [Hooks](Hooks), [Webhooks](Webhooks), [Tokens](Tokens), [Billing](Billing), [Extensions](Extensions).

---
<sub>This page is generated from [`docs/configuration.md`](https://github.com/Dev-Waheed/laravel-shopkit/blob/main/docs/configuration.md). Edit it there.</sub>
