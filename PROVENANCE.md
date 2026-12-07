# Provenance

Where the knowledge in this repository came from. See [CLEANROOM.md](CLEANROOM.md) for the rules.

## v0.1.0 (initial implementation, December 2026)

**Written by:** an AI coding agent (Claude) working for the maintainer, in separate research and implementation sessions.

**The implementer did not read the source code, tests or diffs of Kyon147/laravel-shopify or any other Shopify app library.** Behaviour knowledge about laravel-shopify came only from its README, release notes and the public text of advisory GHSA-vj26-42vf-4x4v, as summarised in the research notes.

| Spec section | Sources | Accessed |
| --- | --- | --- |
| 2 Session tokens | shopify.dev/docs/apps/build/authentication-authorization/session-tokens; …/id-tokens | 2026-12-03 |
| 3 Token exchange, expiring tokens | shopify.dev/docs/apps/build/authentication-authorization/access-tokens (and token-exchange, offline-access-tokens, migrate-to-expiring-offline-access-tokens pages); shopify.dev/changelog/blog/app-security-updates-october-2026 | 2026-12-03 |
| 4 Embedded loads | shopify.dev/docs/apps/build/authentication-authorization/set-embedded-app-authorization; shopify.dev/docs/apps/build/app-home/polaris2 | 2026-12-03 |
| 5 Signatures | shopify.dev/docs/apps/build/webhooks/verify-deliveries; shopify.dev/docs/apps/build/online-store/app-proxies/authenticate-app-proxies | 2026-12-03 |
| 6 Webhooks | shopify.dev/docs/apps/build/webhooks; shopify.dev order-webhooks and troubleshoot-webhooks pages; privacy-law-compliance page | 2026-12-03 |
| 7 GraphQL | shopify.dev/docs/api/admin-graphql; shopify.dev/docs/api/usage/limits | 2026-12-03 |
| 8 Billing | shopify.dev/changelog/posts/shopify-app-pricing-charge-for-usage-recurring-subscriptions-or-both; shopify.dev AppSubscription, AppSubscriptionStatus, appSubscriptionCreate reference | 2026-12-03 |
| 10 Threats | GHSA-vj26-42vf-4x4v advisory text; laravel-shopify release notes v27.1.3, v26.1.1; ex_shopify_app issue #21 (proxy replay) | 2026-12-03 |
| Laravel integration | Docs bundled in the `laravel-rust` 0.1.5 crate (`docs/packages.md`, `container.md`, `handlers.md`, `middleware.md`, `queries.md`, `schema.md`, `queues.md`, `testing.md`, `configuration.md`); `spatie-laravel-package-tools` 0.1.3 docs | 2026-12-03 |

| REST client, pagination, rate limits | shopify.dev/docs/api/admin-rest; shopify.dev/docs/api/usage/limits; shopify.dev/docs/api/usage/pagination-rest | 2026-12-03 |
| Feature scope additions (renewal command, auto-migration, free access by store plan, declined page, login page, after-auth hooks, script tags) | Kyon147/laravel-shopify README and wiki page titles and descriptions (behaviour only, no source) | 2026-12-03 |
| Custom-app mode, lenient domain parsing, REST resource helpers | jeffersongoncalves/laravel-rust-shopify README (feature list only, no source) | 2026-12-03 |

| Extensions (extension tokens, CORS, app embeds, web pixels, Flow, Functions) | shopify.dev pages listed in SPEC §8c | 2026-12-03 |
| Wiki-derived scope (usage route, upgrades, billing on install, grandfathered, manual routes, env webhook lists, per-shop apps, login view, shop deleted event) | Kyon147/laravel-shopify wiki, all 42 pages read for behaviour (cloned wiki repository), no source code | 2026-12-03 |
| Artwork in `assets/art/` (hero scene and feature icons, light and dark) | Generated with ChatGPT image generation from the prompts in `assets/README.md`; no reference images supplied; all text added by `assets/compose.py` | 2026-12-03 |

## Changes after v0.1.0

Add a row per change that used a new source.

| Change | Sources | Accessed |
| --- | --- | --- |
| Parity pass with laravel-shopify fixes from Nov 4 to Dec 5, 2026: managed installs (v27.4.1, #527), webhook `userErrors` (v27.4.2, #528), signature checks after URL changes (v27.4.3), GraphQL billing (#531, issue #513), `FROZEN`/`EXPIRED` statuses (v27.5.0, #530), merchant discounts (issue #515), concurrent `app/uninstalled` and duplicate uninstall events (#538, #539), supply-chain hardening (#540), token-migration backup practice | Messages in the "Laravel Shopify" Discord (#general), which quote release titles and describe the bugs; issue and PR titles only. **No laravel-shopify source, tests or diffs were read.** Each item was checked against ShopKit's own code and implemented from Shopify's documentation | 2026-12-05 |
| Subscription discounts | shopify.dev `AppSubscriptionDiscountInput`, `AppSubscriptionDiscountValueInput`, `AppSubscriptionDiscount` reference; shopify.dev/docs/apps/billing/purchase-adjustments/subscription-discounts | 2026-12-05 |
| Migration recovery window | shopify.dev/changelog/more-resilient-token-exchanges-when-migrating-tokens-without-a-user-session; shopify.dev migrate-to-expiring-offline-access-tokens | 2026-12-05 |
| Pinned action SHAs | `git ls-remote` of each action repository's tag or branch | 2026-12-05 |
| Second parity pass, September 1 to December 5, 2026: application-only access (#524), secret rotation (#529/#532, already supported), Shopify-forced test charges (#534), trial days on reinstall (#537, issue #320), usage input from the query (#512), empty HMAC values (#511), script tag removal (#510), scope caching (#509) and per-shop scopes (#508) (not applicable: ShopKit does not cache scopes), Referer HMAC (#525) and Blade directive (#536) (not applicable), billing return prefix (#535) and middleware groups (#533) (checked), GHSA-vj26-42vf-4x4v (covered earlier) | Discord #general, #announcements and #feature-ideas messages; pull request titles and descriptions; release notes. **No laravel-shopify source, tests or diffs were read.** | 2026-12-05 |
| Application-only access tokens | shopify.dev/docs/apps/build/authentication-authorization/application-only-access-tokens | 2026-12-05 |
| Script tag deprecation | shopify.dev/changelog/online-store-script-tags-deprecation; shopify.dev/docs/apps/build/online-store/script-tag-deprecation | 2026-12-05 |
| Security requirements, network access, IP allowlists, GDPR timing | shopify.dev/changelog (October to December 2026: app-security-updates-new-protections-on-the-way, network-access-declarations-are-now-required-for-apps-that-run-on-the-online-store, ip-allowlists-are-now-required-for-public-apps, updated-handling-of-customer-data-erasure-requests); shopify.dev/docs/apps/build/security/storefront/declare-network-access | 2026-12-05 |
| Gap fixes: Storefront tokens and client, access scopes, subscription cancel, metafields and metaobjects | shopify.dev/docs/api/storefront; Admin GraphQL reference for storefrontAccessTokenCreate, storefrontAccessTokenDelete, Shop.storefrontAccessTokens, appRevokeAccessScopes, appSubscriptionCancel, metafieldsDelete, metaobjectUpsert, metaobjectByHandle; shopify.dev/docs/apps/build/authentication-authorization/app-installation/manage-access-scopes; shopify.dev/docs/api/app-home/apis/authentication-and-data/scopes-api; shopify.dev/docs/apps/launch/billing/managed-pricing | 2026-12-07 |
| Gap fixes: GraphQL pagination, bulk mutations, bulk status/cancel/JSONL results, deprecation header | shopify.dev/docs/api/usage/bulk-operations/queries; shopify.dev/docs/api/usage/bulk-operations/imports; shopify.dev/docs/api/usage/pagination-graphql; shopify.dev/docs/api/admin-rest/usage/versioning; shopify.dev/changelog/graphql-return-actual-deprecation-reasons | 2026-12-07 |
| Webhook URL sync (moving per-shop subscriptions after the app URL changes, `shopkit:sync-webhooks`) | shopify.dev/docs/api/admin-graphql/2026-10/mutations/webhookSubscriptionUpdate; shopify.dev/docs/api/admin-graphql/2026-10/queries/webhookSubscriptions; both operations validated against the 2026-10 Admin schema with the Shopify AI Toolkit | 2026-12-07 |
