# App Store checklist

Shopify reviews public apps against its [app requirements](https://shopify.dev/docs/apps/launch/shopify-app-store/app-store-requirements). This page maps the technical items ShopKit helps with. It is not a substitute for reading the requirements yourself; they change.

| Requirement area | What ShopKit does | What you do |
| --- | --- | --- |
| Authenticate immediately after install | Token exchange on the first embedded load | Load your UI without extra screens |
| Session tokens, no third-party cookies | `EmbeddedPage`, `VerifiedShop`; no cookies in embedded auth | Use App Bridge's `fetch` or `shopify.idToken()` |
| Current App Bridge | Bounce page uses the CDN App Bridge | Load App Bridge from the CDN in your shell |
| Expiring offline tokens | Every install, auto-migration, renewal | Run `shopkit:migrate-tokens` once on old installs |
| GraphQL Admin API | GraphQL client | Avoid REST in new code |
| Mandatory privacy webhooks | Built-in endpoint and receipts | Subscribe with `compliance_topics`; implement real data export and deletion |
| `app/uninstalled` handling | Tokens deleted, shop marked | Stop background work in `on_uninstall` |
| Billing through Shopify | App Pricing checks; legacy Billing API flows | Configure plans; never charge outside Shopify |
| Embedded app framing | `frame-ancestors` header | Keep it if you add your own CSP |
| Valid HMAC / signatures | Webhooks, proxy, OAuth, Flow verified | — |
| Security check | — | Run `shopify app security check` |
| Minimal scopes | — | Request only what you use |
| Theme changes through extensions | App embed links and status, app metafields | Use theme app extensions, not script tags or theme file edits |

## Before you submit

- [ ] Install, use and uninstall on a fresh development store.
- [ ] Reinstall: the app works again without manual steps.
- [ ] Trigger each privacy webhook (`shopify app webhook trigger`) and confirm your handlers act.
- [ ] Open the app in Safari and in a private window.
- [ ] Check plan flows: no plan, upgrade, downgrade, cancel.
- [ ] `cargo run --release -- shopkit:doctor` passes in production.

---
<sub>This page is generated from [`docs/app-store-checklist.md`](https://github.com/Dev-Waheed/laravel-shopkit/blob/main/docs/app-store-checklist.md). Edit it there.</sub>
