# Calling the Admin API

Every way of identifying a shop gives you an `AdminClient`: `shop.admin()` on `VerifiedShop`, `event.admin().await?` in webhook handlers, `proxy.admin().await?` for app proxy requests, and `ShopKit::admin_for_installed` or `single_store_admin()` in jobs.

The client gets a fresh token for every call. You never handle access tokens yourself.

## GraphQL

```rust
use serde_json::json;

let response = admin
    .graphql("query Product($id: ID!) { product(id: $id) { title status } }")
    .variables(json!({ "id": "gid://shopify/Product/1" }))
    .send()
    .await?;

let title = &response.data["product"]["title"];
```

For mutations, check `userErrors`:

```rust
let response = admin.graphql(MUTATION).variables(vars).send().await?;
let errors = response.user_errors("productUpdate");
if !errors.is_empty() { /* show them to the merchant */ }
```

### Rate limits

Shopify limits GraphQL by query cost with a leaky bucket per shop. ShopKit:

- records `extensions.cost.throttleStatus` after every call, per shop, for the whole process;
- waits before sending when the bucket is known to be low (pass a better estimate with `.estimated_cost(200.0)` for heavy queries);
- retries `THROTTLED` errors up to three times after the time the bucket needs to refill;
- retries `429` using `Retry-After`, and `500`/`502`/`503`/`504` twice.

### Token refresh

If Shopify answers `401`, ShopKit refreshes the shop's token once and retries. A second `401` returns `GraphqlError::Unauthorized`. A `403` (`GraphqlError::Forbidden`) means a missing scope or an IP allowlist block.

### Bulk operations

```rust
let id = admin.start_bulk_query("{ products { edges { node { id title } } } }").await?;
// Later, from the bulk_operations/finish webhook or a polling job:
if let Some(url) = admin.bulk_result_url(&id).await? {
    // download the JSONL file
}
```

## Storefront API

Create a Storefront access token for the shop through the Admin API, then query the Storefront API with it. Creating tokens needs an `unauthenticated_*` scope, such as `unauthenticated_read_product_listings`; a shop can have 100 tokens.

```rust
use shopkit::core::storefront::{self, StorefrontClient};

let token = storefront::ensure_token(&admin, "Headless storefront").await?; // reuses a token with this title
let client = StorefrontClient::for_admin(&admin, token.access_token);
let response = client.graphql("{ shop { name } }").send().await?;
```

`storefront::create_token`, `list_tokens` and `delete_token(&admin, &id)` manage tokens directly. The token is a `Secret` and never shows in logs. The client posts to `https://{shop}/api/{version}/graphql.json` with `X-Shopify-Storefront-Access-Token` and never sends the Admin token. It does not retry: `401` is `Unauthorized`, `429` or `430` is `Throttled`.

## Access scopes

```rust
use shopkit::core::scopes;

let granted = scopes::granted(&admin).await?;                       // ["write_products", ...]
let missing = scopes::missing(&admin, &scopes::split(&settings.scopes)).await?;
let revoked = scopes::revoke(&admin, &["read_discounts"]).await?;   // optional scopes only
```

A `write_` scope covers its `read_` scope. Optional scopes (`optional_scopes` in `shopify.app.toml`) are requested in the browser with App Bridge, `await shopify.scopes.request(["read_discounts"])`, which answers `granted-all` or `declined-all`. Shopify refuses to revoke required scopes; that comes back as `Errors(..)`.

## Metafields and metaobjects

```rust
use shopkit::core::metafields::{self, MetafieldInput, MetafieldKey};

metafields::set_metafields(&admin, &[MetafieldInput {
    owner_id: "gid://shopify/Product/1".into(),
    namespace: "custom".into(),
    key: "care_guide".into(),
    kind: "multi_line_text_field".into(),
    value: "Hand wash".into(),
}]).await?;                                       // at most 25 per call, all or nothing
metafields::delete_metafields(&admin, &[MetafieldKey { owner_id, namespace, key }]).await?;

let author = metafields::upsert_metaobject(&admin, "$app:author", "jane", &[("name", "Jane")]).await?;
let found = metafields::metaobject_by_handle(&admin, "$app:author", "jane").await?; // Option<Metaobject>
```

Shopify's `userErrors` come back as `Errors(..)`. For settings that theme app extensions read, use `extensions::set_app_metafields`.

## REST (legacy)

Shopify treats the REST Admin API as legacy, and new public apps must use GraphQL. ShopKit includes a REST client so existing code can move over step by step.

```rust
use serde_json::json;

let rest = admin.rest();

let shop = rest.shop().await?;                                  // GET shop.json
let page = rest.products().list(50, json!({ "vendor": "Acme" })).await?;
let product = rest.products().create(json!({ "title": "Mug" })).await?;
rest.products().update(42, json!({ "title": "Cup" })).await?;
let orders = rest.orders().list(50, json!({ "status": "any" })).await?;
let found = rest.customers().search("email:ada@example.com", 10).await?;
let count = rest.products().count(json!({})).await?;
rest.webhooks().create(json!({ "topic": "orders/create", "address": url, "format": "json" })).await?;

// Anything else: raw verbs. `.json` and the API version are added for you.
let levels = rest.get("inventory_levels", json!({ "location_ids": "1" })).await?;
rest.post("custom_collections", json!({ "custom_collection": { "title": "Sale" } })).await?;
```

Resource helpers: `products()`, `orders()`, `customers()`, `webhooks()`, `script_tags()`, and `resource("custom_collections", "custom_collection")` for any other resource. Each has `list`, `list_page`, `get`, `create`, `update`, `delete` and `count`; `customers()` also has `search`.

### Pagination

`list` returns a `Page` with `items`, `next_page_info` and `previous_page_info`. Follow the cursor:

```rust
let mut page = rest.products().list(250, json!({})).await?;
loop {
    for product in &page.items { /* ... */ }
    let Some(next) = page.next_page_info.clone() else { break };
    page = rest.products().list_page(250, &next).await?;
}
```

### REST rate limits and errors

ShopKit slows down when `X-Shopify-Shop-Api-Call-Limit` is nearly full, retries `429` with `Retry-After` and server errors twice, and refreshes the token once on `401`.

Errors come back as `RestError`. `RestError::Api { status, message }` flattens Shopify's field errors into one line, such as `title: can't be blank`. `RestError::InvalidPath` means the path tried to leave the Admin API (`..`, `//`, a query string); ShopKit never sends such a request.

## Errors at a glance

| Error | Meaning | Usual fix |
| --- | --- | --- |
| `Token(NotInstalled)` | No token for the shop | The shop uninstalled; stop processing it |
| `Token(ReauthorizationRequired)` | The refresh token expired | The merchant opens the app once; schedule [token renewal](Tokens#renewing-dormant-shops) |
| `Token(AppKeyMissing)` | An application-only token was asked for without an app key | Run `shopkit:app-key` and set `SHOPIFY_APP_KEY_ID` (see [Tokens](Tokens#application-only-tokens-recommended)) |
| `Unauthorized` | `401` after a refresh | The app was uninstalled or the token revoked |
| `Forbidden` | `403` | Add the scope, or check the IP allowlist |
| `Throttled` | Still throttled after retries | Reduce query cost or spread work across jobs |
| `Errors(..)` | GraphQL `errors` array | Fix the query; the array has the details |

## Getting the raw token

Some third-party tools need the access token itself:

```rust
let token = admin.access_token().await?;   // a Secret; call .expose() only where it is sent
```

---
<sub>This page is generated from [`docs/api.md`](https://github.com/Dev-Waheed/laravel-shopkit/blob/main/docs/api.md). Edit it there.</sub>
