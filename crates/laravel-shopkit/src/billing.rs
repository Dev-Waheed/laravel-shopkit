//! Plan checks for handlers.

use laravel::axum::http::{HeaderValue, StatusCode};
use laravel::axum::response::{IntoResponse, Response};
use serde_json::json;
pub use shopkit_core::billing::{PlanCheck, Subscription, active_subscriptions, cancel_subscription, pricing_page_url};

use std::collections::HashMap;

use shopkit_core::shop::ShopDomain;

use crate::extract::{VerifiedShop, top_level_redirect};
use crate::service::ShopKit;

/// Header carrying the plan page URL on a `402` response, for the frontend to open with
/// `open(url, "_top")`.
pub const PLAN_REDIRECT_HEADER: &str = "X-ShopKit-Plan-Url";

/// How to answer when the shop has no matching plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanResponse {
    /// `402` JSON with the plan page URL, for `fetch` requests.
    Json,
    /// An HTML page that opens the plan page in the top window, for page loads.
    Page,
}

/// Checks that the shop has an active subscription to one of `plans` (any plan when
/// empty), using Shopify App Pricing. Test subscriptions count only when
/// `SHOPKIT_BILLING_ALLOW_TEST=true`. A pass is remembered per shop for
/// `SHOPKIT_PLAN_CACHE_TTL` seconds (60 by default) in the Laravel cache; a plan change
/// clears it (see [`forget_cached_plan`]).
///
/// ```ignore
/// pub async fn reports(shop: VerifiedShop) -> Result<Json<Value>, Response> {
///     shopkit::billing::require_plan(&shop, &["Pro"], PlanResponse::Json).await?;
///     // ...
/// }
/// ```
pub async fn require_plan(
    shop: &VerifiedShop,
    plans: &[&str],
    respond: PlanResponse,
) -> Result<Subscription, Response> {
    let shopkit = laravel::resolve::<ShopKit>().await.map_err(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())?;
    let settings = shopkit.settings();
    if crate::shops::is_grandfathered(shop.shop()).await.unwrap_or(false) {
        return Ok(Subscription {
            id: "grandfathered".to_owned(),
            name: "Grandfathered".to_owned(),
            status: "ACTIVE".to_owned(),
            test: false,
            trial_days: None,
            current_period_end: None,
        });
    }
    let ttl = settings.plan_cache_ttl;
    if ttl > 0
        && let Some(subscription) = cached_plan(shop.shop(), plans).await
    {
        return Ok(subscription);
    }
    let free = shopkit.free_access();
    if free.is_enabled() {
        match shopkit_core::billing::shop_plan(shop.admin()).await {
            Ok(store_plan) if free.allows(&store_plan) => {
                let subscription = Subscription {
                    id: "free".to_owned(),
                    name: format!("Free ({})", store_plan.display_name),
                    status: "ACTIVE".to_owned(),
                    test: false,
                    trial_days: None,
                    current_period_end: None,
                };
                remember_plan(shop.shop(), plans, &subscription, ttl).await;
                return Ok(subscription);
            }
            Ok(_) => {}
            Err(error) => tracing::warn!(%error, shop = %shop.shop(), "could not read the store plan"),
        }
    }
    let check =
        shopkit_core::billing::check_plan(shop.admin(), plans, &settings.app_handle, settings.billing_allow_test)
            .await
            .map_err(|error| {
                tracing::error!(%error, shop = %shop.shop(), "plan check failed");
                StatusCode::BAD_GATEWAY.into_response()
            })?;
    match check {
        PlanCheck::Allowed(subscription) => {
            remember_plan(shop.shop(), plans, &subscription, ttl).await;
            Ok(subscription)
        }
        PlanCheck::Frozen(subscription) => {
            tracing::info!(shop = %shop.shop(), plan = %subscription.name, "subscription is frozen");
            Err(frozen_response(respond))
        }
        PlanCheck::ChoosePlan(url) => Err(match respond {
            PlanResponse::Page => top_level_redirect(&url),
            PlanResponse::Json => {
                let mut response =
                    (StatusCode::PAYMENT_REQUIRED, laravel::axum::Json(json!({ "plan_url": url }))).into_response();
                if let Ok(value) = HeaderValue::from_str(&url) {
                    response.headers_mut().insert(PLAN_REDIRECT_HEADER, value);
                }
                response
            }
        }),
    }
}

/// The cache entry for a shop's plan checks: one entry per shop, holding the subscription
/// that passed each set of plans, so one `forget` clears them all.
fn plan_cache_key(shop: &ShopDomain) -> String {
    format!("shopkit:plans:{}", shop.as_str())
}

/// The plan list as a map key: lower-cased and sorted, since plan names match without case.
fn plans_key(plans: &[&str]) -> String {
    let mut names: Vec<String> = plans.iter().map(|p| p.to_ascii_lowercase()).collect();
    names.sort();
    names.join("\n")
}

async fn cached_plan(shop: &ShopDomain, plans: &[&str]) -> Option<Subscription> {
    match laravel::cache::get::<HashMap<String, Subscription>>(&plan_cache_key(shop)).await {
        Ok(entry) => entry?.remove(&plans_key(plans)),
        Err(error) => {
            tracing::warn!(%error, %shop, "could not read the plan cache");
            None
        }
    }
}

/// Remembers a passed plan check for `ttl` seconds. Only passes are cached, so a merchant
/// who just picked a plan gets in on the next request.
async fn remember_plan(shop: &ShopDomain, plans: &[&str], subscription: &Subscription, ttl: u64) {
    if ttl == 0 {
        return;
    }
    let key = plan_cache_key(shop);
    let mut entry: HashMap<String, Subscription> = laravel::cache::get(&key).await.ok().flatten().unwrap_or_default();
    entry.insert(plans_key(plans), subscription.clone());
    if let Err(error) = laravel::cache::put(&key, &entry, std::time::Duration::from_secs(ttl)).await {
        tracing::warn!(%error, %shop, "could not write the plan cache");
    }
}

/// Forgets the shop's cached plan checks, so the next [`require_plan`] asks Shopify.
/// ShopKit calls it when a plan changes (the `app_subscriptions/update` webhook or a
/// billing return); call it yourself after changing a subscription another way.
pub async fn forget_cached_plan(shop: &ShopDomain) {
    if let Err(error) = laravel::cache::forget(&plan_cache_key(shop)).await {
        tracing::warn!(%error, %shop, "could not clear the plan cache");
    }
}

/// What a shop with a `FROZEN` subscription gets: `402` with `{"status": "frozen"}` (no
/// plan URL, so the frontend does not offer a second subscription), or a short page.
fn frozen_response(respond: PlanResponse) -> Response {
    const MESSAGE: &str =
        "Billing for this app is paused because the store is frozen. It resumes when the store is active again.";
    match respond {
        PlanResponse::Json => {
            (StatusCode::PAYMENT_REQUIRED, laravel::axum::Json(json!({ "status": "frozen", "message": MESSAGE })))
                .into_response()
        }
        PlanResponse::Page => (
            StatusCode::PAYMENT_REQUIRED,
            laravel::axum::response::Html(format!("<!doctype html><meta charset=\"utf-8\"><p>{MESSAGE}</p>")),
        )
            .into_response(),
    }
}

/// An embedded-app request from a shop with an active subscription to any plan.
///
/// Use it instead of `VerifiedShop` on routes only paying merchants may reach. Shops
/// without a plan get `402` with the plan page URL (see [`PLAN_REDIRECT_HEADER`]).
#[derive(Debug, Clone)]
pub struct Subscribed {
    /// The verified shop.
    pub shop: VerifiedShop,
    /// Its active subscription.
    pub subscription: Subscription,
}

impl<S: Send + Sync> laravel::axum::extract::FromRequestParts<S> for Subscribed {
    type Rejection = Response;

    async fn from_request_parts(
        parts: &mut laravel::axum::http::request::Parts,
        state: &S,
    ) -> Result<Self, Self::Rejection> {
        let shop = VerifiedShop::from_request_parts(parts, state).await?;
        let subscription = require_plan(&shop, &[], PlanResponse::Json).await?;
        Ok(Self { shop, subscription })
    }
}

/// A plan for the legacy Billing API flow (`legacy-billing` feature).
#[cfg(feature = "legacy-billing")]
#[derive(Debug, Clone)]
pub struct BillingPlan {
    /// The plan name, also shown to the merchant.
    pub name: String,
    /// Price, such as `"9.99"`.
    pub amount: String,
    /// ISO currency code, such as `"USD"`.
    pub currency: String,
    /// `Some` for a recurring plan, `None` for a one-time charge.
    pub interval: Option<shopkit_core::billing::legacy::Interval>,
    /// Trial days for recurring plans.
    pub trial_days: u32,
    /// Optional usage line item: `(capped amount, terms)`.
    pub usage: Option<(String, String)>,
    /// Discount for everyone on this plan. A discount from
    /// [`ShopKitServiceProvider::discount_for`](crate::ShopKitServiceProvider::discount_for) wins.
    pub discount: Option<shopkit_core::billing::legacy::Discount>,
}

#[cfg(feature = "legacy-billing")]
impl BillingPlan {
    /// A plan billed every 30 days.
    pub fn monthly(name: &str, amount: &str, currency: &str) -> Self {
        Self {
            name: name.to_owned(),
            amount: amount.to_owned(),
            currency: currency.to_owned(),
            interval: Some(shopkit_core::billing::legacy::Interval::Every30Days),
            trial_days: 0,
            usage: None,
            discount: None,
        }
    }

    /// A plan billed yearly.
    pub fn annual(name: &str, amount: &str, currency: &str) -> Self {
        Self {
            interval: Some(shopkit_core::billing::legacy::Interval::Annual),
            ..Self::monthly(name, amount, currency)
        }
    }

    /// A one-time charge.
    pub fn one_time(name: &str, amount: &str, currency: &str) -> Self {
        Self { interval: None, ..Self::monthly(name, amount, currency) }
    }

    /// Adds trial days.
    pub fn trial_days(mut self, days: u32) -> Self {
        self.trial_days = days;
        self
    }

    /// Adds a usage line item with a cap.
    pub fn usage(mut self, capped_amount: &str, terms: &str) -> Self {
        self.usage = Some((capped_amount.to_owned(), terms.to_owned()));
        self
    }

    /// Discounts this plan for everyone, such as `Discount::percent(20).for_intervals(3)`.
    /// Recurring plans only; Shopify has no discount for one-time charges.
    pub fn discount(mut self, discount: shopkit_core::billing::legacy::Discount) -> Self {
        self.discount = Some(discount);
        self
    }
}

/// Legacy Billing API routes: `GET /api/<prefix>/billing/subscribe?plan=<name>` (called
/// from the embedded app with a session token; answers `{ "confirmation_url": ... }` for
/// the frontend to open with `open(url, "_top")`), and `GET /api/<prefix>/billing/return`
/// (where Shopify sends the merchant back).
#[cfg(feature = "legacy-billing")]
pub mod routes {
    use laravel::axum::extract::RawQuery;
    use laravel::axum::http::header;
    use laravel::container::Inject;
    use shopkit_core::billing::legacy::{self, Plan};
    use shopkit_core::shop::ShopDomain;

    use crate::service::ShopKit;
    use shopkit_core::billing::{sign_return_state, verify_return_state};

    use super::*;
    use crate::clock::unix_now;
    use crate::store::upsert_charge;

    /// Path of the subscribe route inside the `api` group.
    pub fn subscribe_path(prefix: &str) -> String {
        format!("/{}/billing/subscribe", prefix.trim_matches('/'))
    }

    /// Path of the return route inside the `api` group.
    pub fn return_path(prefix: &str) -> String {
        format!("/{}/billing/return", prefix.trim_matches('/'))
    }

    fn query_value(query: Option<&str>, key: &str) -> Option<String> {
        url::form_urlencoded::parse(query?.as_bytes()).find(|(k, _)| k == key).map(|(_, v)| v.into_owned())
    }

    /// `GET /api/<prefix>/billing/subscribe?plan=<name>[&replace=immediately|next_cycle]`.
    /// `replace` controls when an upgrade or downgrade replaces the current plan.
    pub async fn subscribe(shop: VerifiedShop, shopkit: Inject<ShopKit>, RawQuery(query): RawQuery) -> Response {
        let requested = query_value(query.as_deref(), "plan").unwrap_or_default();
        let Some(plan) = shopkit.hooks.plans.iter().find(|p| p.name.eq_ignore_ascii_case(&requested)).cloned() else {
            return (StatusCode::NOT_FOUND, laravel::axum::Json(json!({ "message": "Unknown plan" }))).into_response();
        };
        let return_url = return_url(&shopkit, shop.shop(), &plan.name);
        let replacement = match query_value(query.as_deref(), "replace").as_deref() {
            Some("immediately") => legacy::Replacement::Immediately,
            Some("next_cycle") => legacy::Replacement::NextCycle,
            _ => legacy::Replacement::Standard,
        };
        match create_charge(&shopkit, &shop, &plan, &return_url, shopkit.settings().billing_test, replacement).await {
            Ok((confirmation_url, _id)) => {
                laravel::axum::Json(json!({ "confirmation_url": confirmation_url })).into_response()
            }
            Err(error) => {
                tracing::error!(%error, shop = %shop.shop(), "could not create a charge");
                StatusCode::BAD_GATEWAY.into_response()
            }
        }
    }

    fn return_url(shopkit: &ShopKit, shop: &ShopDomain, plan: &str) -> String {
        let secret = shopkit.app_config().credentials(shop).1.clone();
        let state = sign_return_state(&secret, shop, plan, unix_now() + 3600);
        let base = shopkit.app_config().app_url.as_str().trim_end_matches('/').to_owned();
        format!(
            "{base}/api{}?{}",
            return_path(&shopkit.settings().route_prefix),
            url::form_urlencoded::Serializer::new(String::new()).append_pair("state", &state).finish()
        )
    }

    async fn create_charge(
        shopkit: &ShopKit,
        shop: &VerifiedShop,
        plan: &BillingPlan,
        return_url: &str,
        test: bool,
        replacement: legacy::Replacement,
    ) -> Result<(String, String), shopkit_core::GraphqlError> {
        match plan.interval {
            Some(interval) => {
                let core_plan = Plan {
                    name: plan.name.clone(),
                    amount: plan.amount.clone(),
                    currency: plan.currency.clone(),
                    interval,
                    trial_days: if shopkit.settings().billing_trial_once {
                        crate::store::remaining_trial_days(shop.shop(), plan.trial_days).await
                    } else {
                        plan.trial_days
                    },
                    usage: plan.usage.clone(),
                    discount: shopkit
                        .hooks
                        .discount_for(shop.shop(), &plan.name)
                        .await
                        .or_else(|| plan.discount.clone()),
                };
                legacy::create_subscription_replacing(shop.admin(), &core_plan, return_url, test, replacement).await
            }
            None => {
                legacy::create_one_time(shop.admin(), &plan.name, &plan.amount, &plan.currency, return_url, test).await
            }
        }
    }

    /// Used by `EmbeddedPage` with `billing_on_install`: when the shop has no active
    /// charge (and is not grandfathered or free), creates one for `plan` and returns a
    /// page that opens Shopify's confirmation screen.
    pub(crate) async fn charge_if_unpaid(shopkit: &ShopKit, shop: &VerifiedShop, plan_name: &str) -> Option<Response> {
        if require_plan(shop, &[], PlanResponse::Json).await.is_ok() {
            return None;
        }
        let plan = shopkit.hooks.plans.iter().find(|p| p.name.eq_ignore_ascii_case(plan_name))?.clone();
        let return_url = return_url(shopkit, shop.shop(), &plan.name);
        match create_charge(
            shopkit,
            shop,
            &plan,
            &return_url,
            shopkit.settings().billing_test,
            legacy::Replacement::Standard,
        )
        .await
        {
            Ok((confirmation_url, _)) => Some(top_level_redirect(&confirmation_url)),
            Err(error) => {
                tracing::error!(%error, shop = %shop.shop(), "could not create the install charge");
                None
            }
        }
    }

    /// Path of the usage charge route inside the `api` group.
    pub fn usage_path(prefix: &str) -> String {
        format!("/{}/billing/usage", prefix.trim_matches('/'))
    }

    /// The body of a usage charge request.
    #[derive(Debug, serde::Deserialize)]
    pub struct UsageCharge {
        /// What the charge is for, shown to the merchant.
        pub description: String,
        /// Amount, such as `"0.50"`.
        pub amount: String,
        /// Currency (default `USD`).
        #[serde(default)]
        pub currency: Option<String>,
        /// Optional idempotency key, so retries do not double-charge.
        #[serde(default)]
        pub idempotency_key: Option<String>,
    }

    /// `POST /api/<prefix>/billing/usage` with `{ "description", "amount" }`: records a
    /// usage charge on the shop's active subscription.
    pub async fn usage(shop: VerifiedShop, RawQuery(query): RawQuery, body: laravel::axum::body::Bytes) -> Response {
        // The JSON body wins; query parameters fill in (some frontends send a plain
        // `?description=..&amount=..` POST).
        let mut fields = serde_json::Map::new();
        if let Some(query) = query.as_deref() {
            for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
                fields.insert(key.into_owned(), serde_json::Value::String(value.into_owned()));
            }
        }
        if !body.is_empty() {
            match serde_json::from_slice::<serde_json::Value>(&body) {
                Ok(serde_json::Value::Object(map)) => fields.extend(map),
                _ => {
                    return (
                        StatusCode::UNPROCESSABLE_ENTITY,
                        laravel::axum::Json(json!({ "message": "Body must be a JSON object" })),
                    )
                        .into_response();
                }
            }
        }
        let charge: UsageCharge = match serde_json::from_value(serde_json::Value::Object(fields)) {
            Ok(charge) => charge,
            Err(error) => {
                return (
                    StatusCode::UNPROCESSABLE_ENTITY,
                    laravel::axum::Json(json!({ "message": error.to_string() })),
                )
                    .into_response();
            }
        };
        let line_item = match legacy::usage_line_item(shop.admin()).await {
            Ok(Some(id)) => id,
            Ok(None) => {
                return (StatusCode::CONFLICT, laravel::axum::Json(json!({ "message": "No active usage-based plan" })))
                    .into_response();
            }
            Err(error) => {
                tracing::error!(%error, shop = %shop.shop(), "could not read the usage line item");
                return StatusCode::BAD_GATEWAY.into_response();
            }
        };
        let key = charge.idempotency_key.clone().unwrap_or_else(|| laravel::str::random(32));
        let currency = charge.currency.clone().unwrap_or_else(|| "USD".to_owned());
        match legacy::record_usage(shop.admin(), &line_item, &charge.description, &charge.amount, &currency, &key).await
        {
            Ok(id) => (StatusCode::CREATED, laravel::axum::Json(json!({ "usage_record_id": id }))).into_response(),
            Err(error) => {
                tracing::error!(%error, shop = %shop.shop(), "could not record usage");
                (StatusCode::UNPROCESSABLE_ENTITY, laravel::axum::Json(json!({ "message": error.to_string() })))
                    .into_response()
            }
        }
    }

    /// `GET /api/<prefix>/billing/return?state=...&charge_id=...`.
    ///
    /// The shop and plan come from the signed `state`, never from other parameters, and
    /// the charge is fetched from Shopify with that shop's token before anything is saved.
    pub async fn finish(shopkit: Inject<ShopKit>, RawQuery(query): RawQuery) -> Response {
        let config = shopkit.app_config();
        let Some((shop, plan_name)) = query_value(query.as_deref(), "state")
            .and_then(|state| verify_return_state(&config.signing_secrets(), &state, unix_now()))
        else {
            return (StatusCode::FORBIDDEN, "Invalid or expired billing return").into_response();
        };
        let charge_id = query_value(query.as_deref(), "charge_id").unwrap_or_default();
        let Some(plan) = shopkit.hooks.plans.iter().find(|p| p.name == plan_name).cloned() else {
            return (StatusCode::FORBIDDEN, "Unknown plan").into_response();
        };
        let admin = shopkit.admin_for_installed(&shop);
        let mut test = shopkit.settings().billing_test;
        let (kind, verified_id) = if plan.interval.is_some() {
            match legacy::verify_return(&admin, &charge_id, &plan.name).await {
                Ok(Some(subscription)) => {
                    // Shopify may have made it a test charge (development, staff and
                    // review stores); record what Shopify says, not what we asked for.
                    test = subscription.test;
                    crate::store::start_trial(&shop, subscription.trial_days.unwrap_or(0)).await;
                    ("recurring", Some(subscription.id))
                }
                Ok(None) => ("recurring", None),
                Err(error) => {
                    tracing::error!(%error, %shop, "could not verify a charge");
                    return StatusCode::BAD_GATEWAY.into_response();
                }
            }
        } else {
            let id = if charge_id.starts_with("gid://") {
                charge_id.clone()
            } else {
                format!("gid://shopify/AppPurchaseOneTime/{charge_id}")
            };
            match legacy::verify_one_time_return(&admin, &charge_id, &plan.name).await {
                Ok(true) => ("one_time", Some(id)),
                Ok(false) => ("one_time", None),
                Err(error) => {
                    tracing::error!(%error, %shop, "could not verify a charge");
                    return StatusCode::BAD_GATEWAY.into_response();
                }
            }
        };
        let admin_url = format!("https://{}/admin/apps/{}", shop.as_str(), config.client_id_for(&shop));
        let Some(id) = verified_id else {
            // Declined or not approved: nothing changes.
            let declined = shopkit.settings().billing_declined_url.trim();
            let target = if declined.is_empty() { admin_url } else { declined.to_owned() };
            return (StatusCode::FOUND, [(header::LOCATION, target)]).into_response();
        };
        if let Err(error) = upsert_charge(&shop, &id, kind, &plan.name, "ACTIVE", test).await {
            tracing::error!(%error, %shop, "could not record a charge");
        }
        shopkit
            .hooks
            .run_plan_changed(crate::service::PlanEvent {
                shop: shop.clone(),
                charge_id: id.clone(),
                plan: plan.name.clone(),
                status: "ACTIVE".to_owned(),
            })
            .await;
        (StatusCode::FOUND, [(header::LOCATION, admin_url)]).into_response()
    }
}
