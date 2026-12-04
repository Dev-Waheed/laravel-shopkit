# Instructions for coding agents

## Working on ShopKit itself

1. Follow [CLEANROOM.md](CLEANROOM.md). Do not open the source, tests or diffs of laravel-shopify or any other Shopify app library. Use shopify.dev and the Laravel Rust docs.
2. Write the test first for any security rule; the threat matrix is in `spec/SPEC.md`, section 10.
3. Never accept a raw `&str` shop in a public API. Take `ShopDomain`, and get it from a verified source.
4. Never log, format or put in an error message a token or secret. Wrap them in `Secret`.
5. Run before you finish: `cargo fmt --all`, `cargo clippy --workspace --all-targets --all-features`, `cargo test --workspace --all-features`.
6. Commits are signed off (`git commit -s`). Add a `PROVENANCE.md` row if you used a new source.

## Building an app with ShopKit

- Register `shopkit::ShopKitServiceProvider` in `src/app.rs`.
- Use `VerifiedShop` on every API route the embedded frontend calls, `EmbeddedPage` on the HTML route, and `AppProxy` on app proxy routes. Never read the shop from the query string or a header yourself.
- Use `shop.admin().graphql(..)` for Admin API calls. In jobs, get a client with `ShopKit::admin_for_installed(&shop)` using a shop from a verified webhook or your own database.
- Put slow webhook work in `on_webhook` handlers; they already run in a queued job.
- Handle `customers/data_request`, `customers/redact` and `shop/redact` with `on_webhook`, and list them under `compliance_topics` in `shopify.app.toml`.
- Run `cargo run -- shopkit:doctor` after changing settings.
