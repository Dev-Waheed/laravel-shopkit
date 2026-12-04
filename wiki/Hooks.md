# Hooks

Hooks let your code react to what happens to a shop. Register them on the provider.

| Hook | Runs | Runs in | Event |
| --- | --- | --- | --- |
| `on_install` | The first time a shop gets a token (install or reinstall) | The request that installed | `InstallEvent { shop }` |
| `on_login` | Every verified page load of the embedded app (`EmbeddedPage`) | That request | `InstallEvent { shop }` |
| `on_uninstall` | After `app/uninstalled`, once the tokens are deleted | A queued job | `WebhookEvent` |
| `on_plan_change` | After a verified billing return, or an `app_subscriptions/update` webhook | That request or the webhook request | `PlanEvent { shop, charge_id, plan, status }` |
| `on_shop_redact` | After `shop/redact`, once the tokens are deleted | A queued job | `WebhookEvent` |
| `on_webhook(topic)` | For every delivery of the topic | A queued job | `WebhookEvent` |

```rust
ShopKitServiceProvider::new()
    .on_install(async |event| {
        // Seed default settings, send a welcome email...
        Ok(())
    })
    .on_login(async |event| {
        // Record "last seen"
        Ok(())
    })
    .on_uninstall(async |event| {
        // Stop scheduled work for event.shop
        Ok(())
    })
    .on_plan_change(async |event| {
        // Unlock or lock features
        Ok(())
    })
```

## Errors

- `on_install`, `on_login` and `on_plan_change` errors are logged, and the request continues. The merchant has already approved the install or the charge, so a hook failure must not undo it.
- `on_webhook` and `on_uninstall` errors fail the queued job, so the queue retries it.

## Keep hooks quick

`on_install` and `on_login` run inside a page load. For anything slow, dispatch a job from the hook:

```rust
.on_install(async |event| {
    SeedShop { shop: event.shop.to_string() }.dispatch().await?;
    Ok(())
})
```

## Installing things for each shop

Two options run right after `on_install`:

```rust
ShopKitServiceProvider::new()
    .register_webhooks(["orders/create"])                    // GraphQL webhook subscriptions
    .register_script_tags(["https://cdn.example/widget.js"]) // legacy storefront scripts
    .register_web_pixel(json!({ "accountID": "123" }))       // web pixel settings
```

See [Webhooks](Webhooks#registering-topics-per-shop) and [Extensions](Extensions#web-pixels).

---
<sub>This page is generated from [`docs/hooks.md`](https://github.com/Dev-Waheed/laravel-shopkit/blob/main/docs/hooks.md). Edit it there.</sub>
