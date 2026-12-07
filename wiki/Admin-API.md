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

### Typed data

Deserialize `data` into your own type with `send_as`, or `data_as` on a response. A mismatch is `GraphqlError::Decode`.

```rust
#[derive(serde::Deserialize)]
struct Data { shop: Shop }
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Shop { name: String, myshopify_domain: String }

let data: Data = admin.graphql("{ shop { name myshopifyDomain } }").send_as().await?;
```

### Pagination

`paginate` follows `pageInfo` and collects every node of one connection. The query takes an `$after: String` variable; the first argument is the path to the connection inside `data`, the second the most requests to make.

```rust
let pages = admin
    .graphql("query($after: String) { products(first: 250, after: $after) { nodes { id title } pageInfo { hasNextPage endCursor } } }")
    .paginate("products", 20)
    .await?;
for product in &pages.nodes { /* ... */ }
if let Some(cursor) = pages.next_cursor {
    // More pages remain: resume later with .variables(json!({ "after": cursor })).
}
```

Connections that only select `edges { node }` work too.

### Rate limits

Shopify limits GraphQL by query cost with a leaky bucket per shop. ShopKit:

- records `extensions.cost.throttleStatus` after every call, per shop, for the whole process;
- waits before sending when the bucket is known to be low (pass a better estimate with `.estimated_cost(200.0)` for heavy queries);
- retries `THROTTLED` errors up to three times after the time the bucket needs to refill;
- retries `429` using `Retry-After`, and `500`/`502`/`503`/`504` twice;
- retries twice, after a short pause, when Shopify could not be reached at all (a connection error), for queries only. Mutations are not retried unless you call `.retry_transport_errors(true)`, because running them twice must be harmless.

### Deprecation warnings

When Shopify answers with `X-Shopify-API-Deprecated-Reason`, ShopKit logs a `tracing` warning with the API version and the reason, once per version and reason for the life of the process. Fix the field it names before the version is retired. The same applies to REST calls.

### Token refresh

If Shopify answers `401`, ShopKit refreshes the shop's token once and retries. A second `401` returns `GraphqlError::Unauthorized`. A `403` (`GraphqlError::Forbidden`) means a missing scope or an IP allowlist block.

### Bulk operations

Bulk queries export large data sets in the background:

```rust
use std::time::Duration;

let id = admin.start_bulk_query("{ products { edges { node { id title } } } }").await?;

// Later, from the bulk_operations/finish webhook or a polling job:
let op = admin.wait_for_bulk_operation(&id, Duration::from_secs(5), Duration::from_secs(600)).await?;
// or one check: admin.bulk_operation(&id).await? (None for an unknown ID)
if let Some(url) = op.url.as_deref().or(op.partial_data_url.as_deref()) {
    let mut lines = admin.bulk_results(url).await?;
    while let Some(row) = lines.next().await? {
        // Children of a connection come on their own lines with `__parentId`.
    }
}
```

`BulkOperation` has `status` (`BulkStatus`, with `is_finished()`), `error_code`, `object_count`, `file_size`, `url`, `partial_data_url` (what was produced before a failure), `created_at` and `completed_at`. `bulk_result_url(&id)` still returns just the URL of a completed operation. `bulk_results` reads the file one line at a time, so large exports do not sit in memory; the URL must be `https` and no access token is sent with it.

Bulk mutations run one mutation per line of variables. ShopKit uploads the variables as JSONL through `stagedUploadsCreate` (the access token never goes to the upload target) and then calls `bulkOperationRunMutation`:

```rust
let lines = vec![json!({ "input": { "title": "Mug" } }), json!({ "input": { "title": "Cup" } })];
let id = admin
    .start_bulk_mutation("mutation Call($input: ProductSetInput!) { productSet(input: $input) { product { id } userErrors { message } } }", &lines)
    .await?;
```

The result file has one line per input line, with `__lineNumber`. Cancel a running operation with `admin.cancel_bulk_operation(&id).await?`, which returns the new status (usually `Canceling`).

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

ShopKit slows down when `X-Shopify-Shop-Api-Call-Limit` is nearly full, retries `429` with `Retry-After` and server errors twice, and refreshes the token once on `401`. A `GET` that could not reach Shopify at all is retried twice after a short pause; `POST`, `PUT` and `DELETE` are not. Deprecation reasons are logged once, as for GraphQL.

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
| `Errors(..)` | GraphQL `errors` array, or `userErrors` from a bulk helper | Fix the query; the array has the details |
| `Decode(..)` | `data` did not fit your type, or a bulk result line was not JSON | Match the type to the query |

## Getting the raw token

Some third-party tools need the access token itself:

```rust
let token = admin.access_token().await?;   // a Secret; call .expose() only where it is sent
```

---
<sub>This page is generated from [`docs/api.md`](https://github.com/Dev-Waheed/laravel-shopkit/blob/main/docs/api.md). Edit it there.</sub>
