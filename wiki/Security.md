# Security

This page explains what ShopKit protects against, what it leaves to you, and how to run it safely. To report a vulnerability, see [SECURITY.md](https://github.com/Dev-Waheed/laravel-shopkit/blob/main/SECURITY.md).

## What ShopKit guarantees

| Threat | Protection | Test |
| --- | --- | --- |
| A request acting on another store | The shop only comes from a signature; conflicting `shop` inputs get `403`; clients are bound to one shop | T1, T6 |
| Bypassing auth with paths like `/authenticate` in the URL | Auth is an extractor on the route, never a path match | T2 |
| Logging in with just `?shop=` | A shop name alone grants nothing | T3 |
| Swapping plans or using another store's charge on billing return | The return trusts only a signed state and Shopify's own record, fetched with that store's token | T4 |
| Open redirects | Return targets must be same-origin paths; the bounce page reloads only your app's origin | T5 |
| Forged session tokens | HS256 only (`alg: none` refused), constant-time signature check, `exp`/`nbf`/`aud`/issuer checks | T7 |
| Forged or re-serialised webhooks | HMAC over the raw body, constant-time | T8 |
| Replayed webhooks | Unique webhook ID receipts | T9 |
| Replayed app proxy links | Signed timestamp must be within 5 minutes | T10 |
| Tokens in logs | `Secret` type redacts itself; tokens encrypted at rest | T11 |
| Refresh races locking a shop out | Per-shop lock plus compare-and-swap | T12 |

The full matrix, with test names, is in [spec/SPEC.md](https://github.com/Dev-Waheed/laravel-shopkit/blob/main/spec/SPEC.md#10-threat-matrix).

## What you are responsible for

- **Authorisation inside a shop.** ShopKit tells you which shop (and which staff user or customer) a request is for. Whether that user may do a particular thing is your decision. Check staff permissions with online tokens where it matters.
- **Customer data in proxy and extension requests.** `logged_in_customer_id` and `ExtensionRequest::customer_id()` say who is logged in; still check they own the record they ask for.
- **Custom app routes.** `SingleStore` routes have no Shopify session; protect them with your own authentication.
- **Public endpoints.** Web pixel collectors and proxy routes receive traffic from anyone; rate-limit them and validate input.
- **Privacy requests.** Implement `customers/data_request`, `customers/redact` and `shop/redact` handlers that really export and delete data.
- **Secrets.** Keep `SHOPIFY_API_SECRET`, `SHOPIFY_ACCESS_TOKEN`, `SHOPKIT_SHOP_APPS` and `APP_KEY` in your secret store, not in the repository.

## Hardening checklist

- [ ] `APP_ENV=production` (misconfiguration then stops boot, and test billing is refused).
- [ ] `SHOPKIT_SHOP_BASE_OVERRIDE` unset.
- [ ] HTTPS everywhere; `SHOPIFY_APP_URL` is your production origin.
- [ ] Request only the scopes you use.
- [ ] `shopify app security check` passes.
- [ ] If you use Shopify's IP allowlist, your servers' egress IPs are on it.
- [ ] Error tracking does not capture request headers (`Authorization`) or query strings with `id_token`.
- [ ] Old webhook receipts are pruned on a schedule.

## Rotating secrets

| Secret | How |
| --- | --- |
| Client secret | Set the new one in `SHOPIFY_API_SECRET` and the old one in `SHOPIFY_API_SECRET_PREVIOUS`, deploy, then remove the old one once Shopify uses only the new one |
| `APP_KEY` | Keep the old key as a previous key until tokens are rewritten; otherwise shops must reopen the app |
| Custom app token | Create a new token in the store admin, update `SHOPIFY_ACCESS_TOKEN`, then revoke the old one |

## Content Security Policy

ShopKit sets `frame-ancestors https://<shop> https://admin.shopify.com` on `web` responses so only the admin can frame your pages. If you add your own CSP, keep that directive.

---
<sub>This page is generated from [`docs/security.md`](https://github.com/Dev-Waheed/laravel-shopkit/blob/main/docs/security.md). Edit it there.</sub>
