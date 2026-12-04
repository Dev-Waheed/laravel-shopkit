# Upgrading and versioning

## Versioning policy

ShopKit uses [Semantic Versioning](https://semver.org/). Before `1.0`:

- `0.x.y` → `0.x.(y+1)`: fixes and additions only. Safe to take.
- `0.x` → `0.(x+1)`: may break APIs. Read the [changelog](https://github.com/Dev-Waheed/laravel-shopkit/blob/main/CHANGELOG.md) first.

ShopKit `0.x` follows Laravel Rust `0.1.x` (`laravel-rust = "0.1"`), and CI runs nightly against the newest Laravel Rust release, so breaking changes there show up quickly.

## Minimum supported Rust version

Rust 1.99, the same as Laravel Rust. Raising it is a minor-version change and is noted in the changelog.

## Shopify API versions

ShopKit defaults to a recent stable Admin API version (`2026-10`). Shopify supports each version for at least 12 months. To move ahead of ShopKit's default, set `SHOPIFY_API_VERSION`. Check the Shopify changelog for breaking changes in the GraphQL schema your queries use.

## Upgrading ShopKit

```shell
cargo update -p laravel-shopkit
cargo run -- migrate          # new versions may add migrations
cargo run -- shopkit:doctor
cargo test
```

Every migration ShopKit adds is additive; none rewrite or drop your data.

## Changes to know about

| Version | Change |
| --- | --- |
| 0.1.0 | First release |

---
<sub>This page is generated from [`docs/upgrading.md`](https://github.com/Dev-Waheed/laravel-shopkit/blob/main/docs/upgrading.md). Edit it there.</sub>
