<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/hero-dark.png">
    <img src="assets/hero-light.png" alt="ShopKit: build Shopify apps in Rust" width="100%">
  </picture>
</p>

<p align="center">
  <b>The Shopify app toolkit for <a href="https://github.com/laravel/rust">Laravel Rust</a>.</b><br>
  Auth, tokens, webhooks, billing and every extension type, done right and tested, so you can ship features instead of plumbing.
</p>

<p align="center">
  <a href="https://crates.io/crates/laravel-shopkit"><img src="https://img.shields.io/crates/v/laravel-shopkit?style=flat-square&color=F59E0B&label=crates.io" alt="crates.io"></a>
  <a href="https://docs.rs/laravel-shopkit"><img src="https://img.shields.io/docsrs/laravel-shopkit?style=flat-square&label=docs.rs" alt="docs.rs"></a>
  <a href="https://github.com/Dev-Waheed/laravel-shopkit/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/Dev-Waheed/laravel-shopkit/ci.yml?branch=main&style=flat-square&label=tests" alt="tests"></a>
  <img src="https://img.shields.io/badge/rust-1.99%2B-orange?style=flat-square" alt="Rust 1.99+">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue?style=flat-square" alt="MIT license"></a>
</p>

<p align="center">
  <a href="#-quickstart"><b>Quickstart</b></a> &nbsp;•&nbsp;
  <a href="docs/README.md"><b>Docs</b></a> &nbsp;•&nbsp;
  <a href="docs/recipes.md"><b>Recipes</b></a> &nbsp;•&nbsp;
  <a href="docs/extensions.md"><b>Extensions</b></a> &nbsp;•&nbsp;
  <a href="https://docs.rs/laravel-shopkit"><b>API reference</b></a>
</p>

<br>

```rust
use laravel::prelude::*;
use shopkit::VerifiedShop;

// Your embedded frontend calls fetch("/api/products").
// By the time this runs, ShopKit has verified the session token, found the shop
// and made sure its access token is fresh.
pub async fn products(shop: VerifiedShop) -> laravel::Result<Json<serde_json::Value>> {
    let res = shop
        .admin()
        .graphql("{ products(first: 10) { nodes { title } } }")
        .send()
        .await
        .map_err(|e| laravel::abort_with(502, e.to_string()))?;
    Ok(Json(res.data))
}
```

<br>

## ✨ What you get

<table>
  <tr>
    <td width="33%" valign="top">
      <picture><source media="(prefers-color-scheme: dark)" srcset="assets/icons/auth-dark.png"><img src="assets/icons/auth-light.png" width="56" alt=""></picture>
      <h3>Authentication</h3>
      Session tokens for embedded apps, token exchange, install routes for non‑embedded apps, online tokens and custom apps.
      <br><br><a href="docs/authentication.md">Authentication →</a>
    </td>
    <td width="33%" valign="top">
      <picture><source media="(prefers-color-scheme: dark)" srcset="assets/icons/tokens-dark.png"><img src="assets/icons/tokens-light.png" width="56" alt=""></picture>
      <h3>Expiring tokens</h3>
      Offline tokens that refresh themselves, one refresh per shop across servers, plus automatic migration of legacy tokens.
      <br><br><a href="docs/tokens.md">Tokens →</a>
    </td>
    <td width="33%" valign="top">
      <picture><source media="(prefers-color-scheme: dark)" srcset="assets/icons/webhooks-dark.png"><img src="assets/icons/webhooks-light.png" width="56" alt=""></picture>
      <h3>Webhooks</h3>
      One endpoint with raw‑body HMAC checks, dedupe, queued handlers and the GDPR topics already handled.
      <br><br><a href="docs/webhooks.md">Webhooks →</a>
    </td>
  </tr>
  <tr>
    <td width="33%" valign="top">
      <picture><source media="(prefers-color-scheme: dark)" srcset="assets/icons/billing-dark.png"><img src="assets/icons/billing-light.png" width="56" alt=""></picture>
      <h3>Billing</h3>
      Plan gates for Shopify App Pricing, free and grandfathered shops, and the full legacy Billing API.
      <br><br><a href="docs/billing.md">Billing →</a>
    </td>
    <td width="33%" valign="top">
      <picture><source media="(prefers-color-scheme: dark)" srcset="assets/icons/extensions-dark.png"><img src="assets/icons/extensions-light.png" width="56" alt=""></picture>
      <h3>Extensions</h3>
      The backend for admin, checkout, customer account and POS extensions, theme app embeds, web pixels, Flow and Functions.
      <br><br><a href="docs/extensions.md">Extensions →</a>
    </td>
    <td width="33%" valign="top">
      <picture><source media="(prefers-color-scheme: dark)" srcset="assets/icons/testing-dark.png"><img src="assets/icons/testing-light.png" width="56" alt=""></picture>
      <h3>Testing</h3>
      A fake Shopify for your tests, with helpers that sign session tokens, webhooks, proxy calls and Flow requests.
      <br><br><a href="docs/testing.md">Testing →</a>
    </td>
  </tr>
</table>

<details>
<summary><b>See the full feature list</b></summary>
<br>

**Authentication.** Session tokens for embedded apps (`EmbeddedPage`, `VerifiedShop`) · token exchange on first load · bounce page and App Bridge retry header · install routes for non-embedded apps with a signed state cookie · online (per-user) tokens · single-store custom apps (`SingleStore`) · several custom apps on one codebase (`SHOPKIT_SHOP_APPS`).

**Tokens.** Expiring offline tokens for every install · single-flight refresh with compare-and-swap across servers · fail-open migration of legacy tokens · `shopkit:migrate-tokens` (with a seven-day recovery copy), `shopkit:refresh-tokens` and a daily renewal schedule · encrypted at rest.

**Admin API.** GraphQL with cost-based throttling, retries and bulk operations · REST (legacy) with rate limits, pagination and resource helpers.

**Webhooks.** Raw-body HMAC · dedupe by webhook ID · fast `200` · handlers in queued jobs · built-in uninstall, redact, subscription and scope handling · per-shop registration on install.

**Billing.** `Subscribed` and `require_plan` gates · free access for dev or staff stores · grandfathered shops · legacy recurring, annual, one-time, trials, usage, upgrades and charge on install · a return route that trusts only a signed state and Shopify's record.

**Extensions.** `ExtensionRequest` for admin, checkout, customer account and POS UI extensions, with CORS · theme app extension embed status, editor deep links and app metafields · web pixels on install · Flow actions and triggers · Functions helpers.

**Also.** App proxy verification (`AppProxy`) · `shopkit:doctor` · hooks for every lifecycle event · `shopkit-testing` with `FakeShopify`.

</details>

## 🚀 Quickstart

**1.** Add the crate.

```shell
cargo add laravel-shopkit
```

**2.** Register the provider in `src/app.rs`.

```rust
Application::configure().with_providers(|providers| {
    providers.add(
        ShopKitServiceProvider::new()
            .on_install(async |event| Ok(()))
            .on_webhook("orders/create", async |event| Ok(())),
    );
})
```

**3.** Add your app's keys to `.env`.

```dotenv
SHOPIFY_API_KEY=your-client-id
SHOPIFY_API_SECRET=your-client-secret
SHOPIFY_APP_URL=https://your-app.example
```

**4.** Migrate, check your setup, and run.

```shell
cargo run -- migrate
cargo run -- shopkit:doctor
shopify app dev
```

That's it. Protect API routes with `VerifiedShop` and serve your page from a route that takes `EmbeddedPage`. The [installation guide](docs/installation.md) walks through every step, and [Recipes](docs/recipes.md) has copy‑paste answers for common tasks.

> [!TIP]
> **Ready for Shopify's expiring‑token rules.** Every new install gets an expiring offline token. Older tokens move over on first use, or all at once with `shopkit:migrate-tokens`.

## 🧩 How it fits together

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/architecture-dark.svg">
    <img src="assets/architecture.svg" alt="How ShopKit fits together" width="88%">
  </picture>
</p>

| Crate | Use it when |
| :-- | :-- |
| [`laravel-shopkit`](crates/laravel-shopkit) | You build on Laravel Rust. Most apps add only this one. |
| [`shopkit-core`](crates/shopkit-core) | You use Axum, Actix or another framework ([guide](docs/core-without-laravel.md)). |
| [`shopkit-testing`](crates/shopkit-testing) | You write tests: a fake Shopify and signing helpers. |

## 🛡️ Why ShopKit

- **The shop is a type, not a string.** It only comes from something Shopify signed. Asking for another shop's data gets a `403`.
- **No cookies, no redirect loops.** Embedded auth uses session tokens, so Safari and private windows just work.
- **Tokens take care of themselves.** Refreshed before they expire, safely across servers, and renewed for quiet shops.
- **Every known auth bug is a test.** Cross‑shop access, forged webhooks, replayed requests, billing plan swaps and more. Read the [security model](docs/security.md).

## 📚 Documentation

| Start | Build | Reference | Ship |
| :-- | :-- | :-- | :-- |
| [Installation](docs/installation.md) | [Authentication](docs/authentication.md) | [Commands](docs/commands.md) | [Testing](docs/testing.md) |
| [Configuration](docs/configuration.md) | [Admin API](docs/api.md) | [Routes](docs/routes.md) | [Deployment](docs/deployment.md) |
| [Frontend](docs/frontend.md) | [Webhooks](docs/webhooks.md) | [Database](docs/database.md) | [App Store checklist](docs/app-store-checklist.md) |
| [Recipes](docs/recipes.md) | [Billing](docs/billing.md) | [Glossary](docs/glossary.md) | [Troubleshooting](docs/troubleshooting.md) |
| [Architecture](docs/architecture.md) | [Extensions](docs/extensions.md) | [Specification](spec/SPEC.md) | [FAQ](docs/faq.md) |

More: [Tokens](docs/tokens.md) · [App proxy](docs/app-proxy.md) · [Hooks](docs/hooks.md) · [Security](docs/security.md) · [Upgrading](docs/upgrading.md) · [Using shopkit-core without Laravel](docs/core-without-laravel.md)

<details>
<summary><b>Coming from laravel-shopify (PHP)?</b></summary>
<br>

| laravel-shopify | ShopKit |
| :-- | :-- |
| `verify.shopify` middleware | `VerifiedShop` / `EmbeddedPage` extractors |
| The authenticated shop model | `shop.shop()` and `shopkit::shops::*` |
| GraphQL / REST calls on the shop | `shop.admin().graphql(..)` / `shop.admin().rest()` |
| Webhook jobs | `on_webhook("topic", handler)` |
| After-authenticate jobs | `on_install`, `on_login` |
| Billable middleware, plans | `Subscribed`, `require_plan`, `BillingPlan` |
| Expiring-token commands | `shopkit:migrate-tokens`, `shopkit:recover-token`, `shopkit:refresh-tokens` |

The full map is in [Migrating from laravel-shopify](docs/migrating-from-laravel-shopify.md).

</details>

<details>
<summary><b>Requirements</b></summary>
<br>

| | Version |
| :-- | :-- |
| Rust | 1.99 or newer |
| Laravel Rust (`laravel-rust`) | 0.1.x |
| Database | PostgreSQL, MySQL/MariaDB or SQLite |
| Shopify | A Partner app; Admin API `2026-10` by default |

</details>

## 🤝 Contributing

Pull requests are welcome. ShopKit is written only from public documentation under a [clean‑room process](CLEANROOM.md), and every commit is signed off (`git commit -s`). Start with [CONTRIBUTING.md](CONTRIBUTING.md); coding agents should read [AGENTS.md](AGENTS.md). Found a vulnerability? Please report it privately, as described in [SECURITY.md](SECURITY.md).

**Status:** `0.1` follows Laravel Rust `0.1.x`, which is in beta, so expect breaking changes until both reach `1.0`. See the [changelog](CHANGELOG.md).

**Thanks** to [Kyon147/laravel-shopify](https://github.com/Kyon147/laravel-shopify) and [jeffersongoncalves/laravel-rust-shopify](https://github.com/jeffersongoncalves/laravel-rust-shopify), which inspired ShopKit's feature scope. ShopKit contains no code from either ([acknowledgements](ACKNOWLEDGEMENTS.md)).

<br>

<p align="center">
  <sub>MIT licensed · ShopKit is an independent project, not affiliated with, endorsed by or sponsored by Shopify Inc. or Laravel Holdings Inc. Shopify and Laravel are trademarks of their owners and are used only to describe compatibility.</sub>
</p>
