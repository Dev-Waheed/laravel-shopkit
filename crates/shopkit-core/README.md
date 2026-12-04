# shopkit-core

Framework-agnostic building blocks for Shopify apps in Rust: session and extension token verification, token exchange, expiring offline tokens with single-flight refresh, webhook / app proxy / OAuth / Flow signatures, a cost-aware GraphQL client, a REST client, billing checks, and extension helpers (app embeds, web pixels, Flow, Functions).

Use it from Axum, Actix or any other framework; for Laravel Rust use [`laravel-shopkit`](https://crates.io/crates/laravel-shopkit).

- Guide: https://github.com/Dev-Waheed/laravel-shopkit/blob/main/docs/core-without-laravel.md
- Axum example: https://github.com/Dev-Waheed/laravel-shopkit/blob/main/crates/shopkit-core/examples/axum_app.rs

Not affiliated with Shopify Inc. MIT licensed.
