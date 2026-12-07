# Commands

Run them with `cargo run -- <command>`, or with your built binary in production.

## `shopkit:doctor`

Checks your settings and prints what Shopify needs to know.

```shell
cargo run -- shopkit:doctor
```

It prints the app URL, API version, webhook URL, bounce page, OAuth callback URL and, for custom apps, the configured store. Then it prints the `[webhooks]` section for `shopify.app.toml`: `app/uninstalled`, `app/scopes_update`, `app_subscriptions/update` and every topic with an `on_webhook` handler that is not registered per shop, plus the `compliance_topics` block, all with `uri = "/api/<prefix>/webhooks"`. It exits with status `1` and lists every problem when something is wrong: missing credentials, a non-https app URL, an invalid API version, a missing app handle, a half-configured custom app, or the test-only base override.

It also warns, without failing, when:

- `customers/data_request` or `customers/redact` has no `on_webhook` handler;
- there is no `shopify.app.toml` in the working directory;
- a `shopify.app.toml` or `shopify.app.*.toml` file does not subscribe to `app/uninstalled`, misses a compliance topic, or has no subscription for a topic you handle.

| Option | Meaning |
| --- | --- |
| `--dir <path>` | Folder with the `shopify.app*.toml` files (default: the working directory) |

## `shopkit:make-webhook`

Prints an `on_webhook` handler and the `shopify.app.toml` lines for one topic. It writes no files.

```shell
cargo run -- shopkit:make-webhook orders/paid
```

```text
// src/app.rs, on ShopKitServiceProvider::new():
.on_webhook("orders/paid", async |event| {
    // Runs in a queued job. `event.shop` is verified; `event.payload` is the JSON body.
    // Call the Admin API with `event.admin().await?`.
    tracing::info!(shop = %event.shop, webhook_id = %event.webhook_id, "orders/paid");
    Ok(())
})

# shopify.app.toml, then run `shopify app deploy`:
[[webhooks.subscriptions]]
topics = ["orders/paid"]
uri = "/api/shopkit/webhooks"
```

The topic must be lowercase words joined by `/` or `.` (`orders/paid`, `customer.tags_added`); anything else exits with `1`. Compliance topics get a `compliance_topics` line.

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

## `shopkit:sync-webhooks`

Moves every installed shop's per-shop webhook subscriptions (`register_webhooks`, `SHOPKIT_WEBHOOKS`) to the current webhook URL, and prints that URL. Run it after the app's domain changes. Shops also sync when a merchant opens the app, but shops that do not open it keep getting deliveries at the old URL until then. See [Webhooks](Webhooks#when-the-app-url-changes).

| Option | Meaning |
| --- | --- |
| `--shop <domain>` | Only this shop |
| `--queue` | Dispatch one `SyncWebhooks` job per shop |

## Exit codes

All of them exit with `0` on success and `1` when at least one shop or check failed, so they work in CI and cron alerts.

---
<sub>This page is generated from [`docs/commands.md`](https://github.com/Dev-Waheed/laravel-shopkit/blob/main/docs/commands.md). Edit it there.</sub>
