# Migrating from laravel-shopify

[laravel-shopify](https://github.com/Kyon147/laravel-shopify) is the established package for Shopify apps on Laravel PHP. ShopKit is an independent toolkit for Laravel Rust, so moving over is a rewrite of your app in Rust, not a drop-in swap. This page maps the concepts you already know.

## Concept map

| You use in laravel-shopify | In ShopKit |
| --- | --- |
| `verify.shopify` middleware | `VerifiedShop` for API routes, `EmbeddedPage` for the page route |
| The authenticated shop model | `shop.shop()` (a `ShopDomain`) and the `shopkit::shops` helpers |
| The shop's GraphQL call | `shop.admin().graphql(query).variables(vars).send()` |
| The shop's REST call | `shop.admin().rest().get(path, query)` and resource helpers |
| Webhook jobs per topic | `.on_webhook("topic", handler)` (queued for you) |
| Uninstall handling | Built in; add `.on_uninstall(handler)` for your own cleanup |
| After-authenticate jobs | `.on_install(handler)` (once) and `.on_login(handler)` (every load) |
| Billable middleware | `Subscribed`, or `require_plan(&shop, &["Pro"], ..)` |
| Plans in the database | Shopify App Pricing plans, or `BillingPlan` with `legacy-billing` |
| Free access for some store plans | `SHOPKIT_FREE_FOR_DEV_STORES`, `SHOPKIT_FREE_SHOP_PLANS` |
| Custom billing declined page | `SHOPKIT_BILLING_DECLINED_URL` |
| App proxy middleware | `AppProxy` |
| Script tags on install | Removed (Shopify refuses new script tags since October 2026); `shopkit:remove-script-tags` cleans up old ones |
| Expiring-token migration and renewal commands | `shopkit:migrate-tokens`, `shopkit:refresh-tokens`; `shopkit:recover-token` for a lost migration |
| Percentage discounts for particular merchants | `.discount_for(..)` or `BillingPlan::discount` (`legacy-billing`) |
| Route prefix setting | `SHOPKIT_ROUTE_PREFIX` |
| Manual routes (turning built-in routes off) | `SHOPKIT_DISABLED_ROUTES` |
| Webhooks listed in config | `SHOPKIT_WEBHOOKS` |
| Old API secret during a rotation (`SHOPIFY_API_SECRET_OLD`) | `SHOPIFY_API_SECRET_PREVIOUS` |
| Application-only offline access | Built in: `shopkit:app-key`, then shops survive a lost refresh token |
| Remaining trial days on reinstall | Built in (`SHOPKIT_BILLING_TRIAL_ONCE`) |
| Grandfathered shops | `shopkit::shops::set_grandfathered` |
| Usage charge route | `POST /api/shopkit/billing/usage` |
| Plan upgrades and downgrades | `subscribe?plan=..&replace=..` |
| Billing screen on install | `.billing_on_install("Plan")` |
| Several custom apps on one codebase | `SHOPKIT_SHOP_APPS` or `.app_for_shop(..)` |
| Login page view override | `.login_page(|action| html)` |
| Events: installed, authenticated, uninstalled, deleted, plan activated | `on_install`, `on_login`, `on_uninstall`, `on_shop_redact`, `on_plan_change` |
| Calling your API from app extensions | `VerifiedShop` (admin) and `ExtensionRequest` (checkout, customer accounts, POS), CORS built in |
| Published config file | Environment variables plus `with_config` (no file to publish) |

## Moving your shops' data

Your existing installs keep their tokens in your PHP app's database. To move them:

1. Create ShopKit's tables (`cargo run -- migrate`).
2. For each shop, mark it installed and save its token through ShopKit, so it is encrypted with your new app's key:

   ```rust
   let shopkit = laravel::resolve::<shopkit::ShopKit>().await?;
   let shop = shopkit::ShopDomain::parse(&old_domain)?;
   shopkit::shops::mark_installed(&shop).await?;
   let token = shopkit::core::OfflineToken {
       access_token: shopkit::core::Secret::new(old_token),
       access_expires_at: old_expiry,          // None for a legacy token
       refresh_token: old_refresh.map(shopkit::core::Secret::new),
       refresh_expires_at: old_refresh_expiry,
       scopes: old_scopes,
       version: 0,
   };
   shopkit.tokens().store().save_offline(&shop, &token, None).await?;
   ```

3. Legacy tokens are migrated automatically on first use, or run `shopkit:migrate-tokens`.

Run both apps against the same Shopify app only briefly: whichever refreshes an expiring token first retires the other's copy.

## What is different on purpose

- No session cookies. Embedded auth uses session tokens only.
- The shop is never read from request input, so `?shop=` on API calls is refused when it disagrees with the token.
- Shopify App Pricing is the default billing path.
- New code should use GraphQL; the REST client is there for existing endpoints.

---
<sub>This page is generated from [`docs/migrating-from-laravel-shopify.md`](https://github.com/Dev-Waheed/laravel-shopkit/blob/main/docs/migrating-from-laravel-shopify.md). Edit it there.</sub>
