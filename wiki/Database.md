# Database tables

`cargo run -- migrate` creates these tables. They work on PostgreSQL, MySQL/MariaDB and SQLite.

## `shopkit_shops`

| Column | Type | Notes |
| --- | --- | --- |
| `domain` | string, unique | `my-store.myshopify.com` |
| `status` | string | `installed`, `uninstalled` or `redacted` (`new` for a moment while the first row is written) |
| `grandfathered` | boolean | Passes plan checks without a plan |
| `trial_started_at` | bigint, nullable | When the shop's first free trial began (legacy billing) |
| `installed_at`, `uninstalled_at`, `redacted_at` | bigint, nullable | Unix seconds |
| `created_at`, `updated_at` | timestamps | |

## `shopkit_offline_tokens`

| Column | Type | Notes |
| --- | --- | --- |
| `shop_domain` | string, unique | |
| `access_token` | text | Encrypted |
| `access_expires_at` | bigint, nullable | `NULL` for a legacy token |
| `refresh_token` | text, nullable | Encrypted |
| `refresh_expires_at` | bigint, nullable | |
| `scopes` | text | Comma-separated |
| `version` | bigint | Bumped on every save; used for compare-and-swap |

## `shopkit_online_tokens`

One row per staff member per shop: `shop_domain`, `user_id`, encrypted `access_token`, `expires_at`, `scopes`. Unique on (`shop_domain`, `user_id`).

## `shopkit_webhook_receipts`

| Column | Notes |
| --- | --- |
| `webhook_id` | Unique; this is how repeats are dropped |
| `event_id` | For correlation |
| `topic`, `shop_domain` | |
| `status` | `received`, `processed` or `failed` |
| `received_at`, `processed_at` | Unix seconds |

## `shopkit_legacy_token_backups`

A copy of each legacy token taken just before it is migrated: `shop_domain` (unique), encrypted `access_token`, `backed_up_at` (unix seconds). Rows older than seven days are deleted on the next migration, and a shop's row on uninstall. Used only by `shopkit:recover-token`.

## `shopkit_subscriptions`

Charges ShopKit has seen: `shop_domain`, `charge_id` (unique), `kind` (`recurring` or `one_time`), `name`, `status`, `test`, `synced_at`.

## Querying

Use the helpers rather than raw SQL where you can:

```rust
shopkit::shops::installed().await?          // Vec<ShopDomain>
shopkit::shops::status(&shop).await?        // Option<String>
shopkit::shops::charges(&shop).await?       // Vec<StoredCharge>
shopkit::shops::active_plan(&shop).await?   // Option<String>
shopkit::shops::mark_installed(&shop).await? // for imports
shopkit::shops::set_grandfathered(&shop, true).await?
```

To link your own tables to a shop, store the `domain` string (it never changes for a store) or the `shopkit_shops.id`.

## Encryption key

Tokens are encrypted with `APP_KEY`. If you rotate the key, keep the old key in Laravel's previous-keys setting until every token has been rewritten, or shops will need to open the app again.

---
<sub>This page is generated from [`docs/database.md`](https://github.com/Dev-Waheed/laravel-shopkit/blob/main/docs/database.md). Edit it there.</sub>
