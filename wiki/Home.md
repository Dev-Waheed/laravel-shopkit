<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/Dev-Waheed/laravel-shopkit/main/assets/hero-dark.png">
    <img src="https://raw.githubusercontent.com/Dev-Waheed/laravel-shopkit/main/assets/hero-light.png" width="100%" alt="ShopKit: build Shopify apps in Rust">
  </picture>
</p>

# ShopKit documentation

ShopKit is a toolkit for building Shopify apps with Laravel Rust. These guides take you from a first install to the App Store.

## Start here

1. [Installation](Installation): add ShopKit to a Laravel Rust app and install it on a development store.
2. [Configuration](Configuration): every environment variable and provider option.
3. [Frontend](Frontend): the HTML shell with App Bridge and Polaris, and calling your API.
4. [Recipes](Recipes): copy-paste answers for common tasks.

## Guides

| Guide | Covers |
| --- | --- |
| [Architecture](Architecture) | How the crates fit, design rules, where state lives |
| [Authentication](Authentication) | Embedded apps, bounce page, install routes, online tokens, custom apps, several apps per codebase |
| [Calling the Admin API](Admin-API) | GraphQL, REST, rate limits, bulk operations, errors |
| [Webhooks](Webhooks) | Handlers, built-in topics, GDPR, per-shop registration |
| [Billing](Billing) | App Pricing, plan gates, legacy charges, usage, upgrades, free and grandfathered access |
| [App proxy](App-Proxy) | Signed storefront requests |
| [Tokens](Tokens) | Expiring tokens, refresh, migration, renewal |
| [Hooks](Hooks) | Install, uninstall, login, plan-change and redact hooks |
| [Extensions](Extensions) | Admin, checkout, customer account and POS UI extensions, theme app extensions, web pixels, Flow, Functions |
| [Security](Security) | What ShopKit guarantees, what you own, hardening |
| [Using shopkit-core without Laravel](Using-shopkit-core-without-Laravel) | Axum and other frameworks |

## Reference

| Page | |
| --- | --- |
| [Commands](Commands) | `shopkit:doctor`, `shopkit:make-webhook`, `shopkit:migrate-tokens`, `shopkit:recover-token`, `shopkit:refresh-tokens`, `shopkit:sync-webhooks` |
| [Routes](Routes) | Built-in routes and middleware |
| [Database tables](Database) | The `shopkit_*` tables |
| [Glossary](Glossary) | Shopify and ShopKit terms |
| [Specification](https://github.com/Dev-Waheed/laravel-shopkit/blob/main/spec/SPEC.md) | Every rule with its source, and the threat matrix |
| API reference | [laravel-shopkit](https://docs.rs/laravel-shopkit) · [shopkit-core](https://docs.rs/shopkit-core) · [shopkit-testing](https://docs.rs/shopkit-testing) |

## Shipping

- [Testing](Testing)
- [Deployment](Deployment)
- [App Store checklist](App-Store-Checklist)
- [Troubleshooting](Troubleshooting)
- [FAQ](FAQ)
- [Upgrading and versioning](Upgrading)
- [Migrating from laravel-shopify](Migrating-from-laravel-shopify)

## How the crates fit together

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/Dev-Waheed/laravel-shopkit/main/assets/architecture-dark.png">
  <img src="https://raw.githubusercontent.com/Dev-Waheed/laravel-shopkit/main/assets/architecture.png" alt="How ShopKit fits together">
</picture>

| Crate | Use it when |
| --- | --- |
| `laravel-shopkit` (library `shopkit`) | You build on Laravel Rust. Most apps add only this. |
| `shopkit-core` | You use another Rust framework and want the building blocks without Laravel. |
| `shopkit-testing` | You write tests. Add it as a dev-dependency. |

---
<sub>This page is generated from [`docs/README.md`](https://github.com/Dev-Waheed/laravel-shopkit/blob/main/docs/README.md). Edit it there.</sub>
