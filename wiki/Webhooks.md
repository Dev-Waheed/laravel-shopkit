# Webhooks

All topics arrive at one endpoint: `POST /api/shopkit/webhooks`.

## What happens to a delivery

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/Dev-Waheed/laravel-shopkit/main/assets/webhook-flow-dark.png">
  <img src="https://raw.githubusercontent.com/Dev-Waheed/laravel-shopkit/main/assets/webhook-flow.png" alt="Webhook delivery">
</picture>

1. **Verify.** The HMAC in `X-Shopify-Hmac-Sha256` is checked over the raw body bytes, in constant time. A bad or missing signature gets `401`.
2. **Read headers.** Topic, shop domain and webhook ID are required (`400` without them).
3. **Deduplicate.** The webhook ID (`X-Shopify-Webhook-Id`) is recorded with a unique index. A repeat delivery gets `200` and nothing else happens. A delivery that ShopKit answered with `500` is let through once more, so Shopify's retry is not mistaken for a repeat.
4. **Built-in effects** (below).
5. **Queue your handlers** in a `ProcessWebhook` job, and answer `200` straight away.

Shopify retries failed deliveries only a few times and then removes the subscription, so the endpoint answers quickly and your work runs in the queue. Run a queue worker in production (`cargo run -- queue:work`).

## Handling a topic

```rust
ShopKitServiceProvider::new()
    .on_webhook("orders/create", async |event| {
        let order_id = event.payload["admin_graphql_api_id"].as_str().unwrap_or_default().to_owned();
        let admin = event.admin().await?;          // client for event.shop
        // ...
        Ok(())
    })
    .on_webhook("products/update", async |event| { /* ... */ Ok(()) })
```

`WebhookEvent` has `topic`, `shop`, `webhook_id`, `event_id` and `payload`. Several handlers may share a topic; they run in order. If a handler returns an error, the job fails and the queue retries it, and the receipt is marked `failed`.

Subscribe to the topic too, in `shopify.app.toml`:

```toml
[[webhooks.subscriptions]]
topics = ["app/uninstalled", "app/scopes_update", "app_subscriptions/update", "orders/create", "products/update"]
uri = "/api/shopkit/webhooks"
```

`uri` may be a path relative to `application_url` or a full URL. Shopify only sends `app/uninstalled` to apps that subscribe to it, so keep it in the list: without it ShopKit never learns about uninstalls and keeps the shop's tokens.

You do not have to write this by hand:

- `cargo run -- shopkit:doctor` prints the whole `[webhooks]` section: the three app topics, every topic with an `on_webhook` handler (except topics you register per shop), and the compliance topics. It also reads `shopify.app.toml` and `shopify.app.*.toml` and warns when `app/uninstalled` or a compliance topic is missing, or a handled topic has no subscription. See [Commands](Commands#shopkitdoctor).
- `cargo run -- shopkit:make-webhook orders/paid` prints an `on_webhook` stub and the `shopify.app.toml` lines for one topic.

## Built-in topics

| Topic | What ShopKit does |
| --- | --- |
| `app/uninstalled` | Deletes the shop's tokens and marks it `uninstalled`. Its data stays until `shop/redact`. Your `on_uninstall` handlers then run, once: Shopify can deliver the same uninstall more than once with different webhook IDs, sometimes at the same moment, and only the delivery that changes the shop's status runs them. An uninstall triggered before the shop's latest install (`X-Shopify-Triggered-At`), such as a late retry after a quick reinstall, is ignored, so it cannot delete the new tokens. |
| `shop/redact` | Deletes any remaining tokens and marks the shop `redacted`. Delete the shop's data in your handler. |
| `app_subscriptions/update` | Records the subscription's name and status in `shopkit_subscriptions` and runs `on_plan_change` hooks. |
| `app/scopes_update` | Stores the new scope list on the shop's token. |

## Privacy (GDPR) topics

Every public app must handle three mandatory topics, subscribed with `compliance_topics`:

```toml
[[webhooks.subscriptions]]
compliance_topics = ["customers/data_request", "customers/redact", "shop/redact"]
uri = "/api/shopkit/webhooks"
```

`on_shop_redact(handler)` is shorthand for `on_webhook("shop/redact", handler)`.

```rust
.on_webhook("customers/data_request", async |event| {
    // Collect what you store about event.payload["customer"] and send it to the merchant.
    Ok(())
})
.on_webhook("customers/redact", async |event| {
    // Delete what you store about the customer.
    Ok(())
})
.on_webhook("shop/redact", async |event| {
    // Delete everything you store for event.shop.
    Ok(())
})
```

ShopKit handles `shop/redact` itself (it deletes the tokens), but it keeps no customer data, so `customers/data_request` and `customers/redact` need your handlers. Without one, the delivery still gets `200` (Shopify would otherwise retry and then remove the subscription), ShopKit logs a warning (`no on_webhook handler for a mandatory privacy topic`) with the topic and shop, and `shopkit:doctor` warns too.

Shopify sends `shop/redact` 48 hours after an uninstall, and `customers/redact` 5 days after the merchant's erasure request (since November 2026; it was 10). You have 30 days to act on each.

## Registering topics per shop

App-wide subscriptions in `shopify.app.toml` are the recommended way. For topics only some shops need, ShopKit can subscribe each new install over GraphQL:

```rust
ShopKitServiceProvider::new().register_webhooks(["orders/create", "inventory_levels/update"])
```

You can also list them in `SHOPKIT_WEBHOOKS=orders/create,inventory_levels/update`.

Pass a `WebhookSubscription` instead of a topic to set the options `webhookSubscriptionCreate` takes:

```rust
use shopkit::WebhookSubscription;

ShopKitServiceProvider::new().register_webhooks([
    // Only products from one vendor, with three fields and the `custom` metafields.
    WebhookSubscription::new("products/update")
        .filter("vendor:Acme")
        .include_fields(["id", "title", "updated_at"])
        .metafield_namespaces(["custom"]),
    // Deliver to Google Pub/Sub or Amazon EventBridge instead of ShopKit's endpoint.
    WebhookSubscription::new("orders/create").uri("pubsub://my-project:shopify-orders"),
    WebhookSubscription::new("orders/paid")
        .uri("arn:aws:events:us-east-1::event-source/aws.partner/shopify.com/1234/orders"),
])
```

A subscription with its own `uri` goes straight to Pub/Sub or EventBridge, so your `on_webhook` handlers never see it. Topics registered per shop are left out of the `shopify.app.toml` section that `shopkit:doctor` prints. Each new shop is subscribed to these topics at your webhook URL right after its first token is stored. "Already subscribed" counts as success. A topic counts as failed when Shopify returns `userErrors`, returns no subscription without saying why, or the request fails; the other topics are still tried, and each failure is logged with Shopify's message (`could not subscribe to a webhook topic`). Calling `shopkit::core::webhooks::register_subscriptions` yourself returns the failed topics.

### When the app URL changes

Per-shop subscriptions point at the webhook URL the app had when they were created. When that URL changes (a new `shopify app dev` tunnel, a new domain), ShopKit moves them:

- Registration first lists the shop's subscriptions. A topic already at the current URL is skipped. A subscription that points at ShopKit's webhook path on another host is updated to the current URL (`webhookSubscriptionUpdate`) instead of getting a second subscription next to it. Subscriptions with their own `uri` (Pub/Sub, EventBridge) are never moved.
- ShopKit remembers, per shop in the Laravel cache, the URL it last registered. When an embedded page loads and that URL differs from the current one, it queues `shopkit::jobs::SyncWebhooks` for the shop. Otherwise a page load costs one cache read.
- Shops sync only when a merchant opens the app. After a domain change in production, run `shopkit:sync-webhooks` so shops that do not open the app move too (see [Commands](Commands#shopkitsync-webhooks)).

## Deduplication and event IDs

- Use `event.webhook_id` to recognise a delivery. ShopKit already drops repeats.
- `event.event_id` is shared by every delivery caused by the same merchant action. Use it to correlate, not to deduplicate.

## Receipts

Each delivery leaves a row in `shopkit_webhook_receipts` with status `received`, `processed` or `failed`. Prune old rows with a scheduled task if you receive many webhooks.

## Testing webhooks

With the `laravel` feature of `shopkit-testing`:

```rust
use shopkit_testing::laravel::send_webhook;

send_webhook(&app, "orders/create", "a.myshopify.com", "wh-1", &json!({ "id": 1 })).await.assert_ok();
```

See [Testing](Testing#laravel-helpers).

From the command line, `shopify app webhook trigger --topic orders/create` sends a real test delivery.

---
<sub>This page is generated from [`docs/webhooks.md`](https://github.com/Dev-Waheed/laravel-shopkit/blob/main/docs/webhooks.md). Edit it there.</sub>
