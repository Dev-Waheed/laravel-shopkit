# Commands

Run them with `cargo run -- <command>`, or with your built binary in production.

## `shopkit:doctor`

Checks your settings and prints what Shopify needs to know.

```shell
cargo run -- shopkit:doctor
```

It prints the app URL, API version, webhook URL, bounce page, OAuth callback URL and, for custom apps, the configured store. Then it prints the `[webhooks]` section for `shopify.app.toml`. It exits with status `1` and lists every problem when something is wrong: missing credentials, a non-https app URL, an invalid API version, a missing app handle, a half-configured custom app, or the test-only base override.

## `shopkit:migrate-tokens`

Moves shops from legacy non-expiring tokens to expiring tokens. One-way.

| Option | Meaning |
| --- | --- |
| `--dry-run` | List the shops that would be migrated |
| `--shop <domain>` | Only this shop |
| `--queue` | Dispatch one `MigrateShopToken` job per shop instead of migrating now |

## `shopkit:recover-token`

Restores a shop whose migrated token was lost, from the legacy token ShopKit kept for seven days before migrating it (see [Tokens](Tokens#migrating-legacy-tokens)).

```shell
cargo run -- shopkit:recover-token my-store.myshopify.com
```

Only for a shop whose token is broken. Exits with `1` when there is no copy from the last seven days.

## `shopkit:app-key`

Creates the key pair for [application-only tokens](Tokens#application-only-tokens-recommended): writes the private key to a file and prints the public key to add in the Dev Dashboard, plus the two `.env` lines.

| Option | Meaning |
| --- | --- |
| `--kid <id>` | Key ID (default `shopkit-1`) |
| `--path <file>` | Where to write the private key (default `storage/shopkit-app-key.pem`) |
| `--force` | Replace an existing file |

## `shopkit:remove-script-tags`

Deletes the app's storefront script tags from every installed shop, or one with `--shop <domain>`. Shopify stopped accepting new script tags on October 1, 2026 and stops running them on March 1, 2027. See [Extensions](Extensions#script-tags-removed).

## `shopkit:refresh-tokens`

Renews refresh tokens that expire soon, so shops that have not opened the app keep working.

| Option | Meaning |
| --- | --- |
| `--days <n>` | Renew tokens that expire within `n` days (default `SHOPKIT_RENEWAL_DAYS`, 14) |
| `--dry-run` | List the shops that would be renewed |
| `--shop <domain>` | Only this shop |
| `--queue` | Dispatch one `RenewShopToken` job per shop |

Schedule it with `ShopKitServiceProvider::new().schedule_token_renewal()`.

## Exit codes

All of them exit with `0` on success and `1` when at least one shop or check failed, so they work in CI and cron alerts.

---
<sub>This page is generated from [`docs/commands.md`](https://github.com/Dev-Waheed/laravel-shopkit/blob/main/docs/commands.md). Edit it there.</sub>
