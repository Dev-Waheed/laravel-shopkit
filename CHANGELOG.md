# Changelog

All notable changes to this project are documented here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project uses [Semantic Versioning](https://semver.org/) (0.x: minor versions may break).

## [Unreleased]

Parity with the laravel-shopify fixes announced between November 4 and December 5, 2026 (v27.4.1 to v27.5.0 and later PRs), checked against ShopKit's own behaviour. See PROVENANCE.md.

### Fixed
- `app/uninstalled` delivered more than once (different webhook IDs, possibly at the same moment) now runs `on_uninstall` handlers once. The status change is a conditional update, so exactly one delivery wins.
- An `app/uninstalled` triggered before the shop's latest install (a late Shopify retry after a quick reinstall) no longer deletes the new tokens.
- A delivery answered with `500` is no longer treated as a duplicate when Shopify retries it.
- Per-shop webhook registration: a `webhookSubscriptionCreate` answer with no subscription and no `userErrors` counts as a failure, and a failed request for one topic no longer stops the remaining topics.
- Legacy-token migration: when the save loses a race to a write that did not migrate the token, the new token is saved instead of dropped (the legacy one is already revoked).

### Added
- `PlanCheck::Frozen`: shops whose subscription is `FROZEN` get `402 {"status":"frozen"}` (or a short page) instead of being sent to pick a plan again.
- Subscription discounts (`legacy-billing`): `Discount::percent` / `Discount::amount` with `for_intervals`, `BillingPlan::discount` for a whole plan, and `ShopKitServiceProvider::discount_for` for particular shops.
- Legacy-token backups (`shopkit_legacy_token_backups`, kept seven days) and `shopkit:recover-token <shop>`, which replays Shopify's migration answer for a shop whose new token was lost. `TokenStore` gains optional `backup_legacy` and `legacy_backup`.
- `shopkit_core::webhooks::parse_triggered_at`; `shopkit_testing::signed_webhook_at`, and `signed_webhook` now stamps the current time.
- Tests: extra query parameters on embedded loads (pagination, filters) do not break verification.
- `.github/dependabot.yml` for actions and Cargo; workflows pinned to commit SHAs with least-privilege permissions and `persist-credentials: false`.

### Changed
- `PlanCheck` has a new variant; exhaustive matches on it need a `Frozen` arm.

## [0.1.0] - unreleased

### Added
- `shopkit-core`: shop domains, session-token verification, token exchange, expiring offline tokens with single-flight refresh, legacy token migration, webhook/OAuth/app-proxy signatures, webhook verification and dedupe, cost-aware GraphQL Admin client with bulk queries, App Pricing plan checks, legacy Billing API behind `legacy-billing`.
- `laravel-shopkit`: service provider, `VerifiedShop`, `EmbeddedPage` and `AppProxy` extractors, bounce page, frame-ancestors middleware, webhook endpoint with queued handlers, encrypted database token store, migrations, `shopkit:doctor` and `shopkit:migrate-tokens`.
- `shopkit-testing`: `FakeShopify` server and signing helpers.
- Authorization code install routes with a signed state cookie.
- `register_webhooks` (per-shop GraphQL subscriptions on install), `on_uninstall`.
- Subscription sync from `app_subscriptions/update`, scope sync from `app/scopes_update`, `shops` queries.
- REST Admin API client with rate limiting, retries, pagination, error flattening and resource helpers; GraphQL retries on server errors.
- Custom (single-store) app mode (`SingleStore`, `SHOPIFY_SHOP_DOMAIN`, `SHOPIFY_ACCESS_TOKEN`) with pinned tokens.
- Automatic fail-open migration of legacy tokens; `shopkit:refresh-tokens` and `schedule_token_renewal()`; `--shop` and `--queue` on token commands.
- Free access for development stores and listed store plans; custom declined page; `on_plan_change`, `on_login` hooks; install page for direct visits; script tags on install.
- Extensions: `ExtensionRequest` for checkout, customer account and POS UI extensions; CORS for Shopify's extension origin; `FlowAction` and `flow_trigger`; web pixels on install (`register_web_pixel`, `upsert_web_pixel`); app embed status and theme-editor deep links; Shopify Functions helpers.
- Several custom apps on one codebase (`SHOPKIT_SHOP_APPS`, `app_for_shop`); grandfathered shops; `SHOPKIT_DISABLED_ROUTES`; `SHOPKIT_WEBHOOKS` and `SHOPKIT_SCRIPT_TAGS`; custom install page; `on_shop_redact`.
- POS tokens verified as staff ID tokens (`ExtensionRequest::is_staff_token`), a clear `401` for `Bearer undefined`, `mint_pos_token` test helper; app-data metafields for theme app extensions (`set_app_metafields`).
- Legacy billing: usage charge route, upgrades and downgrades (`replace`), `billing_on_install`.
- `Subscribed` extractor; legacy billing plans (monthly, annual, one-time, trials, usage) with subscribe and return routes.
