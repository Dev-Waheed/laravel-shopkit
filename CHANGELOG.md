# Changelog

All notable changes to this project are documented here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project uses [Semantic Versioning](https://semver.org/) (0.x: minor versions may break).

## [Unreleased]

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
