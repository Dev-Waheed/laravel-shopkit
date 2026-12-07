<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="../assets/hero-dark.png">
    <img src="../assets/hero-light.png" width="100%" alt="ShopKit: build Shopify apps in Rust">
  </picture>
</p>

# ShopKit documentation

ShopKit is a toolkit for building Shopify apps with Laravel Rust. These guides take you from a first install to the App Store.

## Start here

1. [Installation](installation.md): add ShopKit to a Laravel Rust app and install it on a development store.
2. [Configuration](configuration.md): every environment variable and provider option.
3. [Frontend](frontend.md): the HTML shell with App Bridge and Polaris, and calling your API.
4. [Recipes](recipes.md): copy-paste answers for common tasks.

## Guides

| Guide | Covers |
| --- | --- |
| [Architecture](architecture.md) | How the crates fit, design rules, where state lives |
| [Authentication](authentication.md) | Embedded apps, bounce page, install routes, online tokens, custom apps, several apps per codebase |
| [Calling the Admin API](api.md) | GraphQL, REST, rate limits, bulk operations, errors |
| [Webhooks](webhooks.md) | Handlers, built-in topics, GDPR, per-shop registration |
| [Billing](billing.md) | App Pricing, plan gates, legacy charges, usage, upgrades, free and grandfathered access |
| [App proxy](app-proxy.md) | Signed storefront requests |
| [Tokens](tokens.md) | Expiring tokens, refresh, migration, renewal |
| [Hooks](hooks.md) | Install, uninstall, login, plan-change and redact hooks |
| [Extensions](extensions.md) | Admin, checkout, customer account and POS UI extensions, theme app extensions, web pixels, Flow, Functions |
| [Security](security.md) | What ShopKit guarantees, what you own, hardening |
| [Using shopkit-core without Laravel](core-without-laravel.md) | Axum and other frameworks |

## Reference

| Page | |
| --- | --- |
| [Commands](commands.md) | `shopkit:doctor`, `shopkit:make-webhook`, `shopkit:migrate-tokens`, `shopkit:recover-token`, `shopkit:refresh-tokens`, `shopkit:sync-webhooks` |
| [Routes](routes.md) | Built-in routes and middleware |
| [Database tables](database.md) | The `shopkit_*` tables |
| [Glossary](glossary.md) | Shopify and ShopKit terms |
| [Specification](../spec/SPEC.md) | Every rule with its source, and the threat matrix |
| API reference | [laravel-shopkit](https://docs.rs/laravel-shopkit) · [shopkit-core](https://docs.rs/shopkit-core) · [shopkit-testing](https://docs.rs/shopkit-testing) |

## Shipping

- [Testing](testing.md)
- [Deployment](deployment.md)
- [App Store checklist](app-store-checklist.md)
- [Troubleshooting](troubleshooting.md)
- [FAQ](faq.md)
- [Upgrading and versioning](upgrading.md)
- [Migrating from laravel-shopify](migrating-from-laravel-shopify.md)

## How the crates fit together

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../assets/architecture-dark.svg">
  <img src="../assets/architecture.svg" alt="How ShopKit fits together">
</picture>

| Crate | Use it when |
| --- | --- |
| `laravel-shopkit` (library `shopkit`) | You build on Laravel Rust. Most apps add only this. |
| `shopkit-core` | You use another Rust framework and want the building blocks without Laravel. |
| `shopkit-testing` | You write tests. Add it as a dev-dependency. |
