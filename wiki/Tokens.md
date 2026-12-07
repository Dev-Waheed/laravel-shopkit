# Tokens

## Expiring offline tokens

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/Dev-Waheed/laravel-shopkit/main/assets/token-lifecycle-dark.png">
  <img src="https://raw.githubusercontent.com/Dev-Waheed/laravel-shopkit/main/assets/token-lifecycle.png" alt="Offline token lifecycle">
</picture>

An offline token lets your app call the Admin API for a shop without a merchant present. Shopify's expiring offline tokens last about an hour, and each comes with a refresh token that lasts about 90 days. Shopify requires expiring tokens for public apps, and ShopKit asks for them on every install, whether by token exchange or by the authorization code routes.

ShopKit stores, per shop: the access token and its expiry, the refresh token and its expiry, the scopes and a version number. Tokens are encrypted with your `APP_KEY` before they reach the database.

## Refreshing

Before every API call, ShopKit checks the token. If it expires within `SHOPKIT_REFRESH_SKEW` seconds (300), it is refreshed first.

Each refresh returns a new refresh token, and Shopify retires the old one. Two refreshes racing each other could leave a shop with no working token, so ShopKit makes sure only one runs:

- **In one process,** refreshes for the same shop wait for each other. Fifty concurrent requests cause exactly one refresh (there is a test for this).
- **Across servers,** saves are compare-and-swap on the version number. When two servers refresh at once, one save wins and the other server uses the winner's token.

If Shopify still answers `401`, ShopKit refreshes once more and retries.

## When a refresh token expires

A shop that nobody uses for about 90 days loses its refresh token. Without an app key (below), its API calls fail with `ReauthorizationRequired` until a merchant opens the app, when the embedded load runs a new token exchange.

## Application-only tokens (recommended)

Shopify can give your server a token for any store that installed the app, without a merchant and without a refresh token. The app proves who it is by signing a short JWT with its own private key. Each token lasts about an hour, and asking for a new one does not revoke the current one.

ShopKit uses them as a safety net. When a shop's offline token stops working (its refresh token expired or was lost, or a legacy token was revoked by a migration whose result was lost), API calls switch to application-only tokens instead of failing. When the merchant next opens the app, the normal token exchange stores a real offline token and the fallback ends. Uninstalled shops never get one.

Set it up once:

```shell
cargo run -- shopkit:app-key
```

1. The command writes the private key to `storage/shopkit-app-key.pem` and prints a public key (JWK).
2. In the Dev Dashboard, open your app → **Settings** → **Credentials** → **Public keys**, and add the JWK.
3. Add the two lines it prints to `.env`:

```dotenv
SHOPIFY_APP_KEY_ID=shopkit-1
SHOPIFY_APP_PRIVATE_KEY_PATH=storage/shopkit-app-key.pem
# or the PEM itself, with \n for line breaks:
# SHOPIFY_APP_PRIVATE_KEY="-----BEGIN PRIVATE KEY-----\n...\n-----END PRIVATE KEY-----"
```

`shopkit:doctor` shows whether it is on. Keep the private key out of git. To use one directly, for example in a background job:

```rust
let token = shopkit.tokens().app_only_token(&shop).await?; // cached, renewed before expiry
let on_fallback = shopkit.tokens().is_app_only(&shop);
```

ShopKit signs with ES256 (P-256). Application-only tokens cover the GraphQL Admin API.

Without an app key, `app_only_token` fails with `TokenError::AppKeyMissing`, a server setting to fix, not a merchant problem. The automatic fallback is simply off then, and a dead refresh token still gives `ReauthorizationRequired`.

### Renewing dormant shops

`shopkit:refresh-tokens` renews refresh tokens that expire within `SHOPKIT_RENEWAL_DAYS` days (14):

```shell
cargo run -- shopkit:refresh-tokens               # renew what is due
cargo run -- shopkit:refresh-tokens --dry-run     # list what is due
cargo run -- shopkit:refresh-tokens --days 30 --queue
cargo run -- shopkit:refresh-tokens --shop my-store.myshopify.com
```

Schedule it daily with one line:

```rust
ShopKitServiceProvider::new().schedule_token_renewal()   // daily at 03:17
```

Your scheduler must be running (`cargo run -- schedule:work`, or a cron entry for `schedule:run`).

## Migrating legacy tokens

Apps installed before expiring tokens have non-expiring tokens. ShopKit moves them over in three ways:

1. **On the next admin load.** The embedded load exchanges a fresh session token for an expiring token.
2. **On first use** (`SHOPKIT_AUTO_MIGRATE_LEGACY=true`, the default). The first API call with a legacy token swaps it for an expiring one. If that fails, the call continues with the legacy token and the failure is logged.
3. **In bulk:**

```shell
cargo run -- shopkit:migrate-tokens --dry-run
cargo run -- shopkit:migrate-tokens                # migrate now
cargo run -- shopkit:migrate-tokens --queue        # one job per shop
cargo run -- shopkit:migrate-tokens --shop my-store.myshopify.com
```

Migration is one-way: Shopify revokes the legacy token once the new one is issued. So there is no rollback to the old token; what can go wrong is losing the *new* one (a failed write, a database restored from a backup taken before the migration). For that case:

- ShopKit keeps an encrypted copy of each legacy token in `shopkit_legacy_token_backups` just before exchanging it, for seven days, and deletes it on uninstall.
- For those seven days Shopify answers a retry with the original legacy token with the same token pair it issued the first time. `shopkit:recover-token <shop>` uses the copy to get that pair back:

```shell
cargo run -- shopkit:recover-token my-store.myshopify.com
```

Only run it for a shop whose token is broken: a shop that works may have refreshed its pair since. After seven days, the merchant has to open the app to reconnect.

Before a bulk migration, back up your database and try `--shop` on one store first.

## Pinned tokens

A custom app's token from `SHOPIFY_ACCESS_TOKEN` is pinned. ShopKit never refreshes, migrates or deletes it.

## Online tokens

Online tokens belong to one staff member and last about a day. Get one with `shop.online_token().await`; ShopKit caches it until it nears expiry.

To call the Admin API as that staff member, so Shopify applies their permissions as well as the app's, use `admin_online`:

```rust
pub async fn staff_products(shop: VerifiedShop) -> laravel::Result<Json<Value>> {
    let admin = shop.admin_online().await?;          // exchanges an online token on first use
    let data = admin.graphql("{ products(first: 5) { nodes { title } } }").send().await?;
    Ok(Json(data.data))
}
```

`shop.admin()` keeps using the shop's offline token. The online client never refreshes its token; get a new client per request.

## Keeping tokens in the cache (Redis)

Tokens live in the database by default. To keep them in the Laravel cache instead, such as Redis:

```dotenv
SHOPKIT_TOKEN_STORE=cache
SHOPKIT_TOKEN_CACHE_STORE=redis   # a store from your cache config; empty for the default store
```

They are encrypted with `APP_KEY`, as in the database. Saves take a cache lock on the shop, so the version check stays a compare-and-swap across servers. Use a store that keeps entries until they are deleted (Redis without an eviction policy, or the `database` store), not `memory`: an evicted offline token cannot be used from jobs until a merchant opens the app again. `app/scopes_update` updates the cached token's scopes. The receipts, shops and charges tables stay in the database.

`shopkit:migrate-tokens` and `shopkit:refresh-tokens` (and `schedule_token_renewal`) still find shops through the `shopkit_offline_tokens` table, so they do not see tokens kept in the cache yet.

## Storing tokens elsewhere

ShopKit's `TokenStore` trait (in `shopkit-core`) has five required methods, plus optional `backup_legacy` and `legacy_backup` for migration recovery. Implement it to keep tokens in another place, such as a secrets manager, and pass it to `TokenManager::new` when you use `shopkit-core` directly. Encrypt tokens at rest and make `save_offline` a real compare-and-swap.

---
<sub>This page is generated from [`docs/tokens.md`](https://github.com/Dev-Waheed/laravel-shopkit/blob/main/docs/tokens.md). Edit it there.</sub>
