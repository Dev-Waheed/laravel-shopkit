# Troubleshooting

## The app loads a blank page or keeps reloading

- Check that your page has the `shopify-api-key` meta tag before the App Bridge script.
- Check that `SHOPIFY_APP_URL` is the URL the admin loads. The bounce page only reloads URLs on that origin.
- Open the browser console: a `frame-ancestors` error means the response lacks ShopKit's framing header. Make sure the route is in the `web` group, or set the header yourself.

## Every API request returns 401

- The frontend must send `Authorization: Bearer <session token>`. Use `shopify.idToken()` for each request; tokens last about a minute.
- A wrong `SHOPIFY_API_SECRET` makes every token fail the signature check. Run `shopkit:doctor`.
- A server clock that is minutes off makes tokens look expired or not yet valid. Sync the clock (NTP).

## POS requests get 401 "getSessionToken() returns undefined"

The POS extension sent `Bearer undefined`. `shopify.session.getSessionToken()` returns nothing when the account logged into POS lacks permission to use the app. Sign in to POS with an account that has app permissions, and check for a missing token in the extension before calling your API.

## 403 "The request names a different shop"

Your frontend sends `?shop=` or a shop header that does not match the session token. Remove it; the token already says which shop it is.

## Webhooks return 401

- The HMAC is computed over the raw body. A proxy or middleware that rewrites the body breaks it.
- The secret must be the app's client secret. During a rotation, set `SHOPIFY_API_SECRET_PREVIOUS`.

## Webhook handlers never run

- Is a queue worker running? Handlers run in a queued job.
- Is the topic subscribed in `shopify.app.toml` (or with `register_webhooks`)?
- Did the app URL change? Per-shop subscriptions move on the shop's next page load; run `shopkit:sync-webhooks` to move every shop now.
- Check `shopkit_webhook_receipts` for the delivery and its status.

## `ReauthorizationRequired` errors in jobs

The shop's refresh token expired after about 90 days without use. It recovers when a merchant opens the app. Prevent it with `schedule_token_renewal()`.

## `AppKeyMissing` errors

Code asked for an application-only token, but no app key is configured. Run `cargo run -- shopkit:app-key`, register the printed JWK in the Dev Dashboard, and set `SHOPIFY_APP_KEY_ID` and `SHOPIFY_APP_PRIVATE_KEY_PATH`. See [Tokens](Tokens#application-only-tokens-recommended).

## `Forbidden` (403) from the Admin API

The app lacks a scope, or your server's IP is not on the app's IP allowlist. Update `[access_scopes]` and redeploy; merchants approve new scopes the next time they open the app.

## Plan checks fail for every shop

- Set `SHOPIFY_APP_HANDLE`.
- In development, test subscriptions are refused unless `SHOPKIT_BILLING_ALLOW_TEST=true`.
- Development stores can be given free access with `SHOPKIT_FREE_FOR_DEV_STORES=true`.

## The install route says "not configured"

Set `SHOPIFY_SCOPES` and add the callback URL from `shopkit:doctor` to `redirect_urls`.

## Tokens cannot be decrypted after a deploy

`APP_KEY` changed. Restore it, or keep the old key as a previous key until tokens are rewritten. Affected shops recover by opening the app.

---
<sub>This page is generated from [`docs/troubleshooting.md`](https://github.com/Dev-Waheed/laravel-shopkit/blob/main/docs/troubleshooting.md). Edit it there.</sub>
