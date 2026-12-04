# ShopKit specification (v0.1)

Rules use MUST / SHOULD. Each names its public source. Lines marked **[A]** are ShopKit design decisions, not Shopify requirements.

## 1. Shop identity

1.1 A shop MUST be a `ShopDomain`: lowercase `<handle>.myshopify.com`, handle 1–60 of `a-z0-9-`, not starting or ending with `-`. **[A]**
1.2 Code that selects a shop's token MUST receive a `ShopDomain` established from a signed source: a session token's `dest`, a verified webhook's `X-Shopify-Shop-Domain`, a verified app proxy query, or the app's own storage. **[A]**
1.3 When a request carries a session token and also names a shop (`shop` query parameter, `X-Shop-Domain` or `X-Shopify-Shop-Domain` header) that differs from the token's shop, the request MUST be refused with `403`. **[A]** (Hardening against the class of bug described in GHSA-vj26-42vf-4x4v.)

## 2. Session tokens

Source: https://shopify.dev/docs/apps/build/authentication-authorization/session-tokens

2.1 The header `alg` MUST be `HS256`; anything else, including `none`, MUST be rejected before the signature is checked.
2.2 The signature MUST be HMAC-SHA256 over `header.payload` with the client secret, compared in constant time. During a secret rotation the previous secret MAY also be accepted.
2.3 `exp` MUST be in the future and `nbf` in the past, with a leeway of 5 seconds by default, configurable 0–10. **[A]** for the leeway value.
2.4 `aud` MUST equal the client ID.
2.5 The hosts of `iss` and `dest` MUST match; the shop is the host of `dest`.
2.6 Tokens are read from `Authorization: Bearer`, or from the `id_token` query parameter on `GET` only. **[A]**
2.7 A rejected token MUST produce `401` with `X-Shopify-Retry-Invalid-Session-Request: 1`, so App Bridge fetches a new token and retries.

## 3. Token exchange and offline tokens

Sources: https://shopify.dev/docs/apps/build/authentication-authorization/access-tokens/token-exchange, https://shopify.dev/docs/apps/build/authentication-authorization/access-tokens, https://shopify.dev/docs/apps/build/authentication-authorization/migrate-to-expiring-offline-access-tokens

3.1 Exchange: `POST https://{shop}/admin/oauth/access_token` with `client_id`, `client_secret`, `grant_type=urn:ietf:params:oauth:grant-type:token-exchange`, `subject_token=<session token>`, `subject_token_type=urn:ietf:params:oauth:token-type:id_token`, `requested_token_type=urn:shopify:params:oauth:token-type:offline-access-token` (or `…online-access-token`).
3.2 Offline exchanges MUST send `expiring=1`. **[A]** (Shopify requires expiring tokens for public apps from 1 January 2027.)
3.3 An `invalid_subject_token` answer MUST surface as `401` with the retry header (2.7).
3.4 Stored per shop: access token, its expiry, refresh token, its expiry, scopes and a version number. Tokens MUST be encrypted at rest. **[A]** for the version number.
3.5 A token MUST be refreshed when it expires within the refresh skew (300 s by default). **[A]**
3.6 Refresh: `grant_type=refresh_token`, `refresh_token=<token>`. The answer carries a new refresh token.
3.7 Refresh MUST be single-flight per shop within a process (a per-shop lock), and saves MUST be compare-and-swap on the version across processes. A loser re-reads the stored token. **[A]**
3.8 If the refresh token has expired or is rejected, the shop needs re-authorization; the next embedded load runs a new exchange.
3.9 A legacy non-expiring token MUST be upgraded by the next embedded load's exchange, or by `shopkit:migrate-tokens`, which exchanges it with `subject_token_type=urn:shopify:params:oauth:token-type:offline-access-token` and `expiring=1`. This is one-way.

## 4. Embedded page loads

Source: https://shopify.dev/docs/apps/build/authentication-authorization/set-embedded-app-authorization

4.1 A page load with a valid `id_token` is served.
4.2 Without one (or with a stale one), the app MUST redirect to its bounce page with `shopify-reload` set to the same URL minus `id_token`; the bounce page loads App Bridge with the `shopify-api-key` meta tag.
4.3 The bounce page MUST refuse `shopify-reload` targets outside the app's own origin. **[A]**
4.4 A load without `embedded=1` but with a valid `shop` MUST be sent to `https://{shop}/admin/apps/{client_id}`.
4.5 Page responses MUST carry `Content-Security-Policy: frame-ancestors https://{shop} https://admin.shopify.com;`.

## 4b. Authorization code install

Source: https://shopify.dev/docs/apps/build/authentication-authorization/access-tokens/authorization-code-grant

4b.1 `GET /api/<prefix>/auth?shop=` MUST validate the shop, generate 40 random characters of state, set it in an `HttpOnly; Secure; SameSite=Lax` cookie scoped to the callback path for 10 minutes, and redirect (top-level when embedded) to `https://{shop}/admin/oauth/authorize` with `client_id`, `scope` (`SHOPIFY_SCOPES`), `redirect_uri` and `state`.
4b.2 The callback MUST check, in order: the query HMAC and a timestamp within 300 s (401), the `state` against the cookie in constant time (403), a valid shop and `code` (400). Only then exchange the code, with `expiring=1`.
4b.3 After a first install: record the shop, run install hooks, register per-shop webhook topics; then redirect to the app in the shop's admin and clear the cookie.

## 5. Request signatures

5.1 Webhooks (https://shopify.dev/docs/apps/build/webhooks/verify-deliveries): base64 HMAC-SHA256 of the **raw body** bytes in `X-Shopify-Hmac-Sha256`, constant-time compare.
5.2 OAuth redirects (authorization code grant docs): drop `hmac`, sort, join `key=value` with `&`, hex HMAC-SHA256.
5.3 App proxies (https://shopify.dev/docs/apps/build/online-store/app-proxies/authenticate-app-proxies): drop `signature`, join repeated values with `,`, sort `key=value`, concatenate without separators, hex HMAC-SHA256. The docs' example is a known-answer test.
5.4 App proxy requests MUST also have a `timestamp` within 300 s of now. **[A]**

## 6. Webhooks

Sources: https://shopify.dev/docs/apps/build/webhooks, https://shopify.dev/docs/apps/build/compliance/privacy-law-compliance

6.1 One endpoint, `POST /api/<prefix>/webhooks`, for all topics.
6.2 Order: verify HMAC (401 on failure) → require topic, shop and webhook ID headers (400) → record the webhook ID with a unique index; a duplicate answers `200` and does nothing → built-in effects → queue the app's handlers → `200`.
6.3 Deduplicate on `X-Shopify-Webhook-Id`. `X-Shopify-Event-Id` is kept for correlation only.
6.4 `app/uninstalled`: delete the shop's tokens, mark it uninstalled, keep its data until `shop/redact`.
6.5 `shop/redact`: delete tokens, mark the shop redacted; app handlers delete the rest.
6.6 `app_subscriptions/update`: upsert the charge (ID, name, status) in `shopkit_subscriptions`.
6.7 `app/scopes_update`: store the new scope list on the shop's token.
6.8 `register_webhooks([...])` subscribes each newly installed shop over GraphQL (`webhookSubscriptionCreate`); "already taken" counts as success. **[A]**
6.9 Apps MUST subscribe to `customers/data_request`, `customers/redact` and `shop/redact` (`compliance_topics` in `shopify.app.toml`).

## 7. GraphQL Admin API

Sources: https://shopify.dev/docs/api/admin-graphql, https://shopify.dev/docs/api/usage/limits

7.1 `POST https://{shop}/admin/api/{version}/graphql.json` with `X-Shopify-Access-Token`.
7.2 Record `extensions.cost.throttleStatus` per shop; wait when the projected bucket is below the request's estimated cost. **[A]** for the waiting strategy.
7.3 Retry `THROTTLED` errors (up to 3 times) after `(requested − available) / restoreRate` seconds.
7.4 On `401`, refresh once and retry; a second `401` is an error. `403` means a missing scope or an IP allowlist block.

## 7b. REST Admin API (legacy)

Sources: https://shopify.dev/docs/api/admin-rest, https://shopify.dev/docs/api/usage/limits, https://shopify.dev/docs/api/usage/pagination-rest

7b.1 Paths are normalised to `/admin/api/{version}/{path}.json`; paths with `..`, `//`, query or fragment characters MUST be refused without sending.
7b.2 `401` refreshes once; `429` waits `Retry-After` (up to 3 times); `500`/`502`/`503`/`504` retry twice; a nearly full `X-Shopify-Shop-Api-Call-Limit` bucket adds a 500 ms pause. **[A]** for the counts.
7b.3 Field errors are flattened to `field: message` and sorted. **[A]**
7b.4 Pagination reads `page_info` from the `Link` header.

## 7c. Custom (single-store) apps

7c.1 `SHOPIFY_SHOP_DOMAIN` and `SHOPIFY_ACCESS_TOKEN` configure one store with a fixed token. The domain is read leniently (handle, domain or admin URL). **[A]**
7c.2 That token is pinned: never refreshed, migrated or deleted.

## 8. Billing

Sources: https://shopify.dev/docs/apps/launch/billing/managed-pricing, https://shopify.dev/docs/api/admin-graphql/latest/objects/AppSubscription

8.1 Default: Shopify App Pricing. Check `currentAppInstallation.activeSubscriptions` for an `ACTIVE` subscription to an allowed plan; otherwise send the merchant to `https://admin.shopify.com/store/{handle}/charges/{app_handle}/pricing_plans`.
8.2 Test subscriptions MUST NOT unlock plans unless explicitly allowed. **[A]**
8.3 Legacy return URLs MUST carry a `state` signed with the client secret over `shop|plan|expiry` (1 hour). The return handler takes shop and plan only from a valid state. **[A]**
8.4 Legacy Billing API (`legacy-billing` feature): on return, the charge MUST be fetched with the returning shop's own token and MUST be `ACTIVE` and named as the expected plan before anything changes. Return-URL parameters alone never change a plan.

8.5 Free access: when `SHOPKIT_FREE_FOR_DEV_STORES` or `SHOPKIT_FREE_SHOP_PLANS` is set, plan checks first read `shop.plan` and pass partner development stores or listed store plans. **[A]**
8.6 Declined legacy charges redirect to `SHOPKIT_BILLING_DECLINED_URL` when set.

## 8b. Token lifecycle extras

8b.1 With `SHOPKIT_AUTO_MIGRATE_LEGACY` (default on), the first use of a legacy token migrates it; on failure the legacy token is used and the failure logged (fail open). **[A]**
8b.2 `shopkit:refresh-tokens` refreshes tokens whose refresh token expires within N days (default 14), one shop at a time under the same lock and compare-and-swap as 3.7.

## 8c. Extensions

Sources: https://shopify.dev/docs/api/checkout-ui-extensions/latest/target-apis/platform-apis/session-token-api, https://shopify.dev/docs/api/customer-account-ui-extensions/latest/target-apis/platform-apis/session-token-api, https://shopify.dev/docs/apps/build/admin/actions-blocks/connect-app-backend, https://shopify.dev/docs/apps/build/online-store/theme-app-extensions/configuration, https://shopify.dev/docs/api/admin-graphql/latest/mutations/webPixelCreate, https://shopify.dev/docs/apps/build/flow/actions/endpoints

8c.1 Extension tokens (checkout, customer accounts, POS) MUST pass the same HS256, signature, `exp`, `nbf` and `aud` checks as admin tokens. `dest` may be a bare shop host or an https URL; when `iss` is present its host MUST equal `dest`'s. `sub` is exposed as a customer GID only when it is one.
8c.1b POS tokens (`shopify.session.getSessionToken()`) are Shopify OpenID Connect ID tokens with `iss` and `dest` as https shop URLs; they pass both checks and are reported as staff tokens. The user is the account authenticated on POS, not the pinned staff member. Source: https://shopify.dev/docs/api/pos-ui-extensions/latest/target-apis/standard-apis/session-api
8c.1c Bearer values `undefined`, `null` or empty MUST be treated as a missing token, with a message that names the POS permissions cause.
8c.2 Admin session tokens (`VerifiedShop`) still require `iss`, so an extension token cannot be used as an admin token.
8c.3 CORS: for requests to `/api/*` from an allowed origin (default `https://extensions.shopifycdn.com`), answer `OPTIONS` with `204` and allow `Authorization` and `Content-Type`; add `Access-Control-Allow-Origin` to other responses. Other origins get nothing. **[A]**
8c.4 Flow action requests MUST pass the webhook HMAC check over the raw body before parsing.
8c.5 App embed status reads `config/settings_data.json` of the main theme (comments stripped); a block of type `shopify://apps/<app>/blocks/<handle>/<id>` with `disabled: false` is enabled.
8c.6 Web pixel settings are sent as a JSON string; an existing pixel is updated rather than duplicated.

## 8d. Multiple apps

8d.1 `SHOPKIT_SHOP_APPS` maps stores to credentials. A token's unverified `dest` only selects which credentials to verify with; the token must then pass full verification with that app's secret and client ID. **[A]**

## 9. Configuration

`SHOPIFY_API_KEY`, `SHOPIFY_API_SECRET`, `SHOPIFY_API_SECRET_PREVIOUS`, `SHOPIFY_APP_URL`, `SHOPIFY_API_VERSION` (default `2026-10`), `SHOPIFY_APP_HANDLE`, `SHOPKIT_ROUTE_PREFIX` (`shopkit`), `SHOPKIT_JWT_LEEWAY` (5), `SHOPKIT_REFRESH_SKEW` (300), `SHOPKIT_SIGNED_MAX_AGE` (300), `SHOPKIT_BILLING_ALLOW_TEST` (false). In production, a misconfiguration stops boot.

## 10. Threat matrix

| # | Threat | Where tested |
| --- | --- | --- |
| T1 | Cross-shop access via `shop` parameter or shop headers | `laravel-shopkit/tests/app.rs::t1_*`, `shopkit-core/tests/security.rs::t1_*` |
| T2 | Auth bypass by putting `/authenticate` or `/billing` in the URI | `app.rs::t2_t3_*` |
| T3 | Login by shop name alone | `app.rs::t2_t3_*` |
| T4 | Plan swap or another shop's charge on billing return | `security.rs::t4_*`, `features.rs::legacy_billing_*` (feature `legacy-billing`) |
| T5 | Open redirect | `core/src/redirect.rs`, bounce origin check in `app.rs::embedded_page_*` |
| T6 | Shop parameter leaking data when a token is present | Covered by T1 |
| T7 | `alg` confusion, expired, wrong audience, issuer mismatch, `id_token` on non-GET | `core/src/session_token.rs`, `app.rs::t7_*` |
| T8 | Forged or re-serialised webhook body | `security.rs::t8_t9_*`, `app.rs::t8_t9_*` |
| T9 | Replayed webhook | same |
| T10 | Replayed or tampered proxy query | `core/src/signatures.rs`, `app.rs::t10_*` |
| T11 | Tokens in logs or `Debug` output; tokens in plain text at rest | `security.rs::t11_*`, `app.rs::a_valid_session_token_*` |
| T12 | Refresh race retiring a token | `security.rs::t12_*` (50 concurrent requests → 1 refresh; two servers sharing a store) |
