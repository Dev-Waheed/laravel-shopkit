# Billing

ShopKit supports both ways Shopify apps charge merchants:

| | Shopify App Pricing (default) | Billing API (`legacy-billing` feature) |
| --- | --- | --- |
| Where plans live | Partner Dashboard | Your code (`BillingPlan`) |
| Who shows the plan page | Shopify | You, through a confirmation URL |
| What ShopKit does | Checks the active subscription | Creates charges, verifies returns, records them |
| Status | Shopify's recommended path for new apps | Legacy; an app on App Pricing cannot create these charges |

## Gating routes with Shopify App Pricing

Set up plans in the Partner Dashboard and set `SHOPIFY_APP_HANDLE`. Then require a plan:

```rust
use shopkit::billing::{PlanResponse, Subscribed, require_plan};

/// Any active plan.
pub async fn reports(paid: Subscribed) -> String {
    format!("{} is on {}", paid.shop.shop(), paid.subscription.name)
}

/// A specific plan.
pub async fn export(shop: VerifiedShop) -> Result<Json<Value>, Response> {
    require_plan(&shop, &["Pro", "Enterprise"], PlanResponse::Json).await?;
    // ...
}
```

Without a matching plan:

- `PlanResponse::Json` (and `Subscribed`) answers `402` with `{ "plan_url": ... }` and the `X-ShopKit-Plan-Url` header. Your frontend opens it with `open(planUrl, "_top")`.
- `PlanResponse::Page` returns a page that opens the plan page in the top window, for full page loads.

The plan page is `https://admin.shopify.com/store/<store>/charges/<app handle>/pricing_plans`.

Plan checks ask Shopify (`currentAppInstallation.activeSubscriptions`). A check that passes is remembered per shop in the Laravel cache for `SHOPKIT_PLAN_CACHE_TTL` seconds (60 by default; `0` turns it off), so a busy page does not call Shopify on every request. Only passes are cached: a merchant who just picked a plan gets in on the next request. The cache is cleared when the plan changes, through the `app_subscriptions/update` webhook (subscribe to it in `shopify.app.toml`) or a legacy billing return. If you change a subscription another way, clear it yourself with `shopkit::billing::forget_cached_plan(&shop).await`. With several servers, use a shared cache store (Redis or `database`) so the webhook clears it everywhere.

Only `ACTIVE` subscriptions count; `FROZEN`, `PENDING`, `CANCELLED`, `DECLINED` and `EXPIRED` do not.

A `FROZEN` subscription means Shopify paused billing because the store itself is frozen (usually an unpaid Shopify bill). The merchant already has a plan, so ShopKit does not send them to pick one again: `PlanResponse::Json` and `Subscribed` answer `402` with `{ "status": "frozen" }` and no plan URL, and `PlanResponse::Page` shows a short message. The subscription becomes `ACTIVE` again when the store is unfrozen. `check_plan` returns `PlanCheck::Frozen` for it.

### Test charges

On a paying store, a test subscription does not unlock the app unless `SHOPKIT_BILLING_ALLOW_TEST=true`, so a free test charge can never stand in for a real one.

Shopify makes **every** charge a test charge on stores that cannot pay: partner development stores, staff stores (Shopify's app reviewers use these), Plus sandboxes and affiliate stores. ShopKit checks the store's plan and accepts the test subscription there, so the App Store review and your own dev stores work without any setting. The legacy billing return records the charge's real `test` flag.

## Free access

Let some stores use the app without a plan:

```dotenv
SHOPKIT_FREE_FOR_DEV_STORES=true     # partner development stores
SHOPKIT_FREE_SHOP_PLANS=Staff        # store plans by name, comma-separated
```

Matching stores pass `Subscribed` and `require_plan` with a subscription named `Free (<store plan>)`.

## Legacy Billing API

Enable the feature and define plans:

```toml
laravel-shopkit = { version = "0.1", features = ["legacy-billing"] }
```

```rust
use shopkit::BillingPlan;

ShopKitServiceProvider::new()
    .plan(BillingPlan::monthly("Pro", "9.99", "USD").trial_days(7))
    .plan(BillingPlan::annual("Pro Yearly", "99.00", "USD"))
    .plan(BillingPlan::monthly("Growth", "19.00", "USD").usage("500.00", "$0.01 per order"))
    .plan(BillingPlan::one_time("Setup", "49.00", "USD"))
```

### The flow

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/Dev-Waheed/laravel-shopkit/main/assets/billing-flow-dark.png">
  <img src="https://raw.githubusercontent.com/Dev-Waheed/laravel-shopkit/main/assets/billing-flow.png" alt="Legacy billing: subscribe and return">
</picture>

1. Your frontend calls `GET /api/shopkit/billing/subscribe?plan=Pro` with its session token.
2. ShopKit creates the charge and answers `{ "confirmation_url": ... }`. Open it with `open(url, "_top")`.
3. The merchant approves or declines on Shopify's page.
4. Shopify sends the browser to `GET /api/shopkit/billing/return?state=...&charge_id=...`.
5. ShopKit reads the shop and plan **only from the signed `state`**, fetches the charge from Shopify with that shop's token, and accepts it only if it is `ACTIVE` and has the plan's name. Then it records the charge, runs `on_plan_change` hooks and opens the app in the admin.

Forged states, charge IDs from another shop and plan swaps change nothing. Declined charges go to `SHOPKIT_BILLING_DECLINED_URL`, or back to the app.

Set `SHOPKIT_BILLING_TEST=true` during development to create test charges. Production refuses to boot with it on.

### Lower-level functions

`shopkit::core::billing::legacy` has `create_subscription`, `create_one_time`, `verify_return`, `verify_one_time_return` and `record_usage` if you want your own routes.

```rust
use shopkit::core::billing::legacy::record_usage;

record_usage(shop.admin(), &line_item_id, "42 orders synced", "0.42", "USD", &idempotency_key).await?;
```

### Discounts

Shopify can take a percentage or a fixed amount off the recurring price, for a number of billing intervals or for good. Give a discount to everyone on a plan:

```rust
use shopkit::{BillingPlan, Discount};

.plan(BillingPlan::monthly("Pro", "20.00", "USD").discount(Discount::percent(20).for_intervals(3)))
```

Or only to particular shops, such as partners or early customers. The lookup runs each time ShopKit creates a recurring charge; return `None` for the plan's own discount:

```rust
const PARTNERS: &[&str] = &["agency-store.myshopify.com", "early-bird.myshopify.com"];

.discount_for(|shop, _plan| async move {
    PARTNERS.contains(&shop.as_str()).then(|| Discount::percent(50).for_intervals(6))
})
```

`Discount::percent(20)` is 20% off (ShopKit sends Shopify the fraction `0.2`). Without `for_intervals` the discount lasts as long as the subscription. A discount starts when the merchant approves the charge, and Shopify ends any trial at that point. One-time charges cannot be discounted.

### One free trial per shop

A trial starts when the merchant approves a plan with trial days, and ShopKit remembers it across uninstalls. Reinstalling later only offers the days that are left; the day the trial started counts as used, so installing and uninstalling on the same day does not give a new trial each time. Give a shop a fresh trial with `shopkit::shops::reset_trial(&shop)`, or turn this off with `SHOPKIT_BILLING_TRIAL_ONCE=false`.

### Upgrades and downgrades

Add `replace` to the subscribe call to choose when a new plan replaces the current one:

| `replace` | Effect |
| --- | --- |
| (none) | Shopify's default: upgrades apply now, downgrades at the end of the cycle |
| `immediately` | Replace the current plan now |
| `next_cycle` | Replace it at the start of the next billing cycle |

```js
await api("/api/shopkit/billing/subscribe?plan=Enterprise&replace=immediately");
```

### Usage charges

For plans with a usage line item (`BillingPlan::monthly(..).usage("100.00", "$0.01 per order")`):

```js
await api("/api/shopkit/billing/usage", {
  method: "POST",
  headers: { "Content-Type": "application/json" },
  body: JSON.stringify({ description: "42 orders synced", amount: "0.42", idempotency_key: "sync-2026-12-03" }),
});
```

Some frontends send a plain POST with `?description=..&amount=..` instead of JSON; the route reads both (the JSON body wins).

The route finds the usage line item of the shop's active subscription and answers `201` with the usage record's ID, or `409` when the shop has no usage-based plan. Pass an idempotency key so retries never charge twice. From jobs, call `legacy::usage_line_item` and `legacy::record_usage` directly.

### Charging on install

```rust
ShopKitServiceProvider::new()
    .plan(BillingPlan::monthly("Pro", "9.99", "USD").trial_days(7))
    .billing_on_install("Pro")
```

When a merchant opens the app without an active charge (and is not grandfathered or on free access), `EmbeddedPage` creates a `Pro` charge and sends them to Shopify's confirmation screen. Once they approve, the app loads normally.

## Cancelling a subscription

```rust
let cancelled = shopkit::core::billing::cancel_subscription(admin, &subscription_id, true).await?;
assert_eq!(cancelled.status, "CANCELLED");
```

`subscription_id` is the subscription's global ID or its numeric charge ID. Pass `true` to credit the merchant for the rest of the billing period. It needs no feature flag: it works for Billing API subscriptions, including ones created before a move to App Pricing. App Pricing merchants change or cancel their plan on Shopify's plan page.

## Grandfathered shops

Let particular shops use the app without a plan, such as early customers:

```rust
shopkit::shops::set_grandfathered(&shop, true).await?;
```

Grandfathered shops pass `Subscribed` and `require_plan` with a subscription named `Grandfathered`.

## Checking charge status

```rust
let charges = shopkit::shops::charges(&shop).await?;      // everything recorded, newest first
let plan = shopkit::shops::active_plan(&shop).await?;     // Option<String>

let live = shopkit::billing::active_subscriptions(admin).await?; // straight from Shopify
```

Recorded charges stay current when you subscribe to `app_subscriptions/update`; ShopKit updates the row and runs `on_plan_change` for every change.

## Reacting to plan changes

```rust
ShopKitServiceProvider::new().on_plan_change(async |event| {
    tracing::info!(shop = %event.shop, plan = %event.plan, status = %event.status, "plan changed");
    Ok(())
})
```

---
<sub>This page is generated from [`docs/billing.md`](https://github.com/Dev-Waheed/laravel-shopkit/blob/main/docs/billing.md). Edit it there.</sub>
