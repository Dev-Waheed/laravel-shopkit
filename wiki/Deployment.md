# Deployment

## Production checklist

**Settings**
- [ ] `APP_ENV=production`, a stable `APP_KEY`, and `SHOPIFY_*` credentials set as server secrets, not committed.
- [ ] `SHOPIFY_APP_URL` is your https domain and matches `application_url` in `shopify.app.toml`.
- [ ] `SHOPKIT_SHOP_BASE_OVERRIDE` and `SHOPKIT_BILLING_TEST` are unset (production refuses to boot with test billing on).
- [ ] `cargo run --release -- shopkit:doctor` exits with `0`.

**Shopify configuration**
- [ ] Webhook subscriptions, including the three `compliance_topics`, point at `/api/shopkit/webhooks`.
- [ ] `redirect_urls` includes `/api/shopkit/auth/callback` if you use the install routes.
- [ ] `shopify app deploy`, then `shopify app security check`.

**Processes**
- [ ] A queue worker runs (`queue:work`). Webhook handlers and token jobs need it.
- [ ] The scheduler runs if you use `schedule_token_renewal()`.
- [ ] Migrations ran (`migrate --force`).

**Network**
- [ ] Your load balancer is trusted (`trust_proxies`), so URLs and IPs are correct.
- [ ] If your app uses Shopify's IP allowlist, your server's egress IPs are on it.

## Several servers

ShopKit is safe to run on many servers at once:

- Token refreshes are compare-and-swap on a version column, so two servers never overwrite each other.
- Webhook deduplication uses a unique index, so a delivery is processed once even if two servers receive it.
- Throttle state is per process; each server backs off on its own.

## Local development

`shopify app dev` starts a tunnel and updates your app URLs. Set `SHOPIFY_APP_URL` to the tunnel URL it prints (or let the CLI write it to your `.env`). Laravel answers only the hosts in `APP_URL` in production, but checks nothing locally, so tunnels work.

## Rotating the client secret

1. Generate a new secret in the Partner Dashboard.
2. Set `SHOPIFY_API_SECRET` to the new one and `SHOPIFY_API_SECRET_PREVIOUS` to the old one, and deploy.
3. When Shopify stops using the old secret, remove `SHOPIFY_API_SECRET_PREVIOUS`.

During step 2, session tokens, webhooks and proxy requests signed with either secret are accepted.

## Monitoring

Watch the logs for these messages:

| Log message | Meaning |
| --- | --- |
| `automatic token migration failed` | A legacy token could not be migrated; the shop keeps working on it |
| `could not subscribe to a webhook topic` | Per-shop registration failed for a topic |
| `rejected a webhook` | A delivery without the required headers |
| `an install hook failed` | Your `on_install` code returned an error |

Rows with `status = 'failed'` in `shopkit_webhook_receipts` show deliveries whose handlers failed.

---
<sub>This page is generated from [`docs/deployment.md`](https://github.com/Dev-Waheed/laravel-shopkit/blob/main/docs/deployment.md). Edit it there.</sub>
