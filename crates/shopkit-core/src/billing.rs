//! Billing checks.
//!
//! Shopify App Pricing (formerly Managed Pricing) is the default for new apps: plans are
//! set up in the Partner Dashboard and merchants pick one on Shopify's hosted page. The
//! app only needs to check which subscription is active and send merchants without one
//! to the plan page. The older Billing API mutations are behind the `legacy-billing`
//! feature.
//!
//! Sources:
//! - <https://shopify.dev/docs/apps/launch/billing/managed-pricing>
//! - <https://shopify.dev/docs/api/admin-graphql/latest/objects/AppSubscription>
//! - <https://shopify.dev/docs/api/admin-graphql/latest/enums/AppSubscriptionStatus>
//! - <https://shopify.dev/docs/api/admin-graphql/latest/mutations/appSubscriptionCancel>

use serde::{Deserialize, Serialize};
#[cfg(feature = "legacy-billing")]
use serde_json::Value;

use crate::graphql::{AdminClient, GraphqlError};
use crate::shop::ShopDomain;

/// An app subscription, as the Admin API reports it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Subscription {
    /// The subscription's global ID.
    pub id: String,
    /// The plan name.
    pub name: String,
    /// `ACTIVE`, `PENDING`, `FROZEN`, `CANCELLED`, `DECLINED` or `EXPIRED`.
    pub status: String,
    /// Whether it is a test charge.
    #[serde(default)]
    pub test: bool,
    /// Trial length in days.
    #[serde(default)]
    pub trial_days: Option<i64>,
    /// When the current billing period ends.
    #[serde(default)]
    pub current_period_end: Option<String>,
}

const ACTIVE_SUBSCRIPTIONS: &str = r#"query ShopKitActiveSubscriptions {
  currentAppInstallation {
    activeSubscriptions { id name status test trialDays currentPeriodEnd }
  }
}"#;

/// The shop's active subscriptions.
pub async fn active_subscriptions(admin: &AdminClient) -> Result<Vec<Subscription>, GraphqlError> {
    let response = admin.graphql(ACTIVE_SUBSCRIPTIONS).estimated_cost(10.0).send().await?;
    let list = response.data["currentAppInstallation"]["activeSubscriptions"].clone();
    serde_json::from_value(list).map_err(|_| GraphqlError::BadResponse)
}

/// Cancels one of the shop's app subscriptions and returns it with its new status
/// (`CANCELLED`). `subscription_id` is a global ID or a bare numeric charge ID. With
/// `prorate`, Shopify credits the merchant for the unused part of the billing period.
///
/// Works for subscriptions created with the Billing API, including those that predate a
/// move to App Pricing. Merchants change or cancel App Pricing plans on Shopify's plan page.
pub async fn cancel_subscription(
    admin: &AdminClient,
    subscription_id: &str,
    prorate: bool,
) -> Result<Subscription, GraphqlError> {
    let id = if !subscription_id.is_empty() && subscription_id.bytes().all(|b| b.is_ascii_digit()) {
        format!("gid://shopify/AppSubscription/{subscription_id}")
    } else {
        subscription_id.to_owned()
    };
    let mutation = r#"mutation ShopKitCancel($id: ID!, $prorate: Boolean) {
  appSubscriptionCancel(id: $id, prorate: $prorate) {
    appSubscription { id name status test trialDays currentPeriodEnd }
    userErrors { field message }
  }
}"#;
    let response =
        admin.graphql(mutation).variables(serde_json::json!({ "id": id, "prorate": prorate })).send().await?;
    let errors = response.user_errors("appSubscriptionCancel");
    if !errors.is_empty() {
        return Err(GraphqlError::Errors(serde_json::Value::Array(errors)));
    }
    serde_json::from_value(response.data["appSubscriptionCancel"]["appSubscription"].clone())
        .map_err(|_| GraphqlError::BadResponse)
}

/// What a plan check decided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanCheck {
    /// The shop has one of the plans. Carries the matching subscription.
    Allowed(Subscription),
    /// The shop has no matching plan. Send the merchant to this URL.
    ChoosePlan(String),
    /// The shop's matching subscription is `FROZEN`: Shopify paused billing because the
    /// store itself is frozen (usually an unpaid Shopify bill). Do not send the merchant
    /// to pick a plan again: they already have one, and it resumes when the store does.
    Frozen(Subscription),
}

/// Checks that the shop has an `ACTIVE` subscription to one of `plans` (any plan when
/// `plans` is empty). Test charges are refused unless `allow_test` is set, so a
/// production app cannot be unlocked with a free test subscription.
pub async fn check_plan(
    admin: &AdminClient,
    plans: &[&str],
    app_handle: &str,
    allow_test: bool,
) -> Result<PlanCheck, GraphqlError> {
    let subscriptions = active_subscriptions(admin).await?;
    let check = classify(&subscriptions, plans, allow_test, || pricing_page_url(admin.shop(), app_handle));
    // Shopify turns every charge on a development, staff or sandbox store into a test
    // charge, whatever the app asked for. Those stores (and Shopify's own app reviewers)
    // must still get in, so a test subscription counts when the store cannot pay.
    if !allow_test
        && matches!(check, PlanCheck::ChoosePlan(_))
        && subscriptions.iter().any(|s| s.test)
        && shop_plan(admin).await.is_ok_and(|plan| plan.forces_test_charges())
    {
        return Ok(classify(&subscriptions, plans, true, || pricing_page_url(admin.shop(), app_handle)));
    }
    Ok(check)
}

fn classify(
    subscriptions: &[Subscription],
    plans: &[&str],
    allow_test: bool,
    pricing_page: impl FnOnce() -> String,
) -> PlanCheck {
    if let Some(active) = find_with_status(subscriptions, plans, allow_test, "ACTIVE") {
        return PlanCheck::Allowed(active);
    }
    if let Some(frozen) = find_with_status(subscriptions, plans, allow_test, "FROZEN") {
        return PlanCheck::Frozen(frozen);
    }
    PlanCheck::ChoosePlan(pricing_page())
}

#[cfg(test)]
fn decide(subscriptions: &[Subscription], plans: &[&str], allow_test: bool) -> Option<Subscription> {
    find_with_status(subscriptions, plans, allow_test, "ACTIVE")
}

fn find_with_status(
    subscriptions: &[Subscription],
    plans: &[&str],
    allow_test: bool,
    status: &str,
) -> Option<Subscription> {
    subscriptions
        .iter()
        .find(|s| {
            s.status.eq_ignore_ascii_case(status)
                && (allow_test || !s.test)
                && (plans.is_empty() || plans.iter().any(|p| p.eq_ignore_ascii_case(&s.name)))
        })
        .cloned()
}

/// The store's own Shopify plan, used to give development and staff stores free access.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShopPlan {
    /// The plan's display name, such as `Basic`, `Shopify Plus` or `Development`.
    pub display_name: String,
    /// Whether it is a partner development store.
    pub partner_development: bool,
    /// Whether it is a Shopify Plus store.
    pub shopify_plus: bool,
}

impl ShopPlan {
    /// Whether Shopify makes every app charge on this store a test charge: partner
    /// development stores, staff and review stores, sandboxes and affiliate stores.
    pub fn forces_test_charges(&self) -> bool {
        let name = self.display_name.to_ascii_lowercase();
        self.partner_development
            || ["develop", "staff", "sandbox", "affiliate", "partner test", "partner_test"]
                .iter()
                .any(|marker| name.contains(marker))
    }
}

/// Reads the store's Shopify plan.
pub async fn shop_plan(admin: &AdminClient) -> Result<ShopPlan, GraphqlError> {
    let response = admin
        .graphql("query ShopKitShopPlan { shop { plan { publicDisplayName partnerDevelopment shopifyPlus } } }")
        .estimated_cost(2.0)
        .send()
        .await?;
    let plan = &response.data["shop"]["plan"];
    Ok(ShopPlan {
        display_name: plan["publicDisplayName"].as_str().unwrap_or_default().to_owned(),
        partner_development: plan["partnerDevelopment"].as_bool().unwrap_or(false),
        shopify_plus: plan["shopifyPlus"].as_bool().unwrap_or(false),
    })
}

/// Which stores use the app for free, whatever their subscription.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FreeAccess {
    /// Partner development stores.
    pub development_stores: bool,
    /// Store plans by display name, compared case-insensitively, such as `Staff`.
    pub shop_plans: Vec<String>,
}

impl FreeAccess {
    /// Whether any free-access rule is set.
    pub fn is_enabled(&self) -> bool {
        self.development_stores || !self.shop_plans.is_empty()
    }

    /// Whether `plan` qualifies.
    pub fn allows(&self, plan: &ShopPlan) -> bool {
        (self.development_stores && plan.partner_development)
            || self.shop_plans.iter().any(|p| p.eq_ignore_ascii_case(&plan.display_name))
    }
}

/// Shopify's hosted plan selection page for App Pricing.
pub fn pricing_page_url(shop: &ShopDomain, app_handle: &str) -> String {
    format!("https://admin.shopify.com/store/{}/charges/{}/pricing_plans", shop.handle(), app_handle)
}

/// Signs a billing return token binding `shop` and `plan` until `expires_at`. Put it in
/// the return URL so the return handler knows which shop and plan it is for without
/// trusting request input.
pub fn sign_return_state(secret: &crate::secret::Secret, shop: &ShopDomain, plan: &str, expires_at: i64) -> String {
    use base64::Engine;
    use hmac::{KeyInit, Mac};
    let payload = format!("{}|{}|{expires_at}", shop.as_str(), plan);
    let mut mac = hmac::Hmac::<sha2::Sha256>::new_from_slice(secret.expose().as_bytes()).expect("any key length");
    mac.update(payload.as_bytes());
    let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    format!("{}.{}", encoded.encode(payload), encoded.encode(mac.finalize().into_bytes()))
}

/// Checks a token from [`sign_return_state`] and returns its shop and plan.
pub fn verify_return_state(secrets: &[&crate::secret::Secret], state: &str, now: i64) -> Option<(ShopDomain, String)> {
    use base64::Engine;
    use hmac::{KeyInit, Mac};
    let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let (payload_b64, signature_b64) = state.split_once('.')?;
    let payload = encoded.decode(payload_b64).ok()?;
    let signature = encoded.decode(signature_b64).ok()?;
    let valid = secrets.iter().any(|secret| {
        let Ok(mut mac) = hmac::Hmac::<sha2::Sha256>::new_from_slice(secret.expose().as_bytes()) else { return false };
        mac.update(&payload);
        mac.verify_slice(&signature).is_ok()
    });
    if !valid {
        return None;
    }
    let payload = String::from_utf8(payload).ok()?;
    let mut parts = payload.splitn(3, '|');
    let shop = ShopDomain::parse(parts.next()?).ok()?;
    let plan = parts.next()?.to_owned();
    let expires_at: i64 = parts.next()?.parse().ok()?;
    (expires_at > now).then_some((shop, plan))
}

/// Older Billing API flows, for apps that have not moved to App Pricing. Shopify calls
/// the Billing API legacy; an app that opted into App Pricing cannot create these charges.
#[cfg(feature = "legacy-billing")]
pub mod legacy {
    use serde_json::json;

    use super::*;

    /// How often a recurring charge bills.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Interval {
        /// Every 30 days.
        Every30Days,
        /// Yearly.
        Annual,
    }

    /// What happens to the current subscription when a new one is approved.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub enum Replacement {
        /// Shopify's default: upgrades apply now, downgrades at the end of the cycle.
        #[default]
        Standard,
        /// Replace the current subscription immediately.
        Immediately,
        /// Replace it at the start of the next billing cycle.
        NextCycle,
    }

    impl Replacement {
        fn as_graphql(self) -> &'static str {
            match self {
                Self::Standard => "STANDARD",
                Self::Immediately => "APPLY_IMMEDIATELY",
                Self::NextCycle => "APPLY_ON_NEXT_BILLING_CYCLE",
            }
        }
    }

    /// A recurring plan.
    #[derive(Debug, Clone)]
    pub struct Plan {
        /// Plan name; also what [`verify_return`] checks against.
        pub name: String,
        /// Price per interval.
        pub amount: String,
        /// ISO currency code.
        pub currency: String,
        /// Billing interval.
        pub interval: Interval,
        /// Trial days.
        pub trial_days: u32,
        /// Optional usage line item: capped amount and terms.
        pub usage: Option<(String, String)>,
        /// Optional discount on the recurring price.
        pub discount: Option<Discount>,
    }

    /// A discount on the recurring part of a subscription (`appSubscriptionCreate`'s
    /// `discount`). Use it for one merchant (a partner, an early customer) by returning
    /// it from your app's discount lookup, or for everyone on a plan.
    #[derive(Debug, Clone, PartialEq)]
    pub struct Discount {
        /// What comes off each interval.
        pub value: DiscountValue,
        /// How many billing intervals it lasts. `None` means for as long as the
        /// subscription runs.
        pub intervals: Option<u32>,
    }

    /// The size of a [`Discount`].
    #[derive(Debug, Clone, PartialEq)]
    pub enum DiscountValue {
        /// A share of the price, from `0.0` to `1.0` (`0.2` is 20% off). Shopify takes
        /// the fraction, not the whole number.
        Percentage(f64),
        /// A fixed amount off, such as `"5.00"`, in the plan's currency.
        Amount(String),
    }

    impl Discount {
        /// `percent`% off, such as `Discount::percent(20)` for 20% off. Values over 100
        /// are capped at 100.
        pub fn percent(percent: u32) -> Self {
            Self { value: DiscountValue::Percentage(f64::from(percent.min(100)) / 100.0), intervals: None }
        }

        /// A fixed amount off each interval, such as `Discount::amount("5.00")`.
        pub fn amount(amount: &str) -> Self {
            Self { value: DiscountValue::Amount(amount.to_owned()), intervals: None }
        }

        /// Limits the discount to the first `intervals` billing intervals (at least 1).
        pub fn for_intervals(mut self, intervals: u32) -> Self {
            self.intervals = Some(intervals.max(1));
            self
        }

        fn to_graphql(&self) -> Value {
            let value = match &self.value {
                DiscountValue::Percentage(share) => json!({ "percentage": share.clamp(0.0, 1.0) }),
                // `AppSubscriptionDiscountValueInput.amount` is a bare Decimal in the plan's currency.
                DiscountValue::Amount(amount) => json!({ "amount": amount }),
            };
            let mut discount = json!({ "value": value });
            if let Some(intervals) = self.intervals {
                discount["durationLimitInIntervals"] = json!(intervals);
            }
            discount
        }
    }

    /// The `lineItems` input for `appSubscriptionCreate`.
    pub(crate) fn line_items(plan: &Plan) -> Vec<Value> {
        let interval = match plan.interval {
            Interval::Every30Days => "EVERY_30_DAYS",
            Interval::Annual => "ANNUAL",
        };
        let mut recurring = json!({
            "price": { "amount": plan.amount, "currencyCode": plan.currency },
            "interval": interval,
        });
        if let Some(discount) = &plan.discount {
            recurring["discount"] = discount.to_graphql();
        }
        let mut items = vec![json!({ "plan": { "appRecurringPricingDetails": recurring } })];
        if let Some((cap, terms)) = &plan.usage {
            items.push(json!({
                "plan": { "appUsagePricingDetails": {
                    "cappedAmount": { "amount": cap, "currencyCode": plan.currency },
                    "terms": terms,
                }}
            }));
        }
        items
    }

    /// Creates a subscription and returns `(confirmation_url, subscription_id)`. Send the
    /// merchant to the confirmation URL (top-level, not inside the iframe).
    pub async fn create_subscription(
        admin: &AdminClient,
        plan: &Plan,
        return_url: &str,
        test: bool,
    ) -> Result<(String, String), GraphqlError> {
        create_subscription_replacing(admin, plan, return_url, test, Replacement::Standard).await
    }

    /// [`create_subscription`] for an upgrade or downgrade, choosing when the new plan
    /// replaces the current one.
    pub async fn create_subscription_replacing(
        admin: &AdminClient,
        plan: &Plan,
        return_url: &str,
        test: bool,
        replacement: Replacement,
    ) -> Result<(String, String), GraphqlError> {
        let line_items = line_items(plan);
        let mutation = r#"mutation ShopKitSubscribe($name: String!, $lineItems: [AppSubscriptionLineItemInput!]!, $returnUrl: URL!, $trialDays: Int, $test: Boolean, $replacementBehavior: AppSubscriptionReplacementBehavior) {
  appSubscriptionCreate(name: $name, lineItems: $lineItems, returnUrl: $returnUrl, trialDays: $trialDays, test: $test, replacementBehavior: $replacementBehavior) {
    confirmationUrl
    appSubscription { id }
    userErrors { field message }
  }
}"#;
        let response = admin
            .graphql(mutation)
            .variables(json!({
                "name": plan.name,
                "lineItems": line_items,
                "returnUrl": return_url,
                "trialDays": plan.trial_days,
                "test": test,
                "replacementBehavior": replacement.as_graphql(),
            }))
            .send()
            .await?;
        let errors = response.user_errors("appSubscriptionCreate");
        if !errors.is_empty() {
            return Err(GraphqlError::Errors(Value::Array(errors)));
        }
        let result = &response.data["appSubscriptionCreate"];
        match (result["confirmationUrl"].as_str(), result["appSubscription"]["id"].as_str()) {
            (Some(url), Some(id)) => Ok((url.to_owned(), id.to_owned())),
            _ => Err(GraphqlError::BadResponse),
        }
    }

    /// Checks a charge after the merchant returns from the confirmation page.
    ///
    /// The `charge_id` comes from the return URL and cannot be trusted on its own, so the
    /// charge is fetched with **this shop's** token (a charge that belongs to another shop
    /// is not visible) and must be `ACTIVE` and named `expected_plan`. Never change the
    /// shop's plan from return-URL parameters alone.
    pub async fn verify_return(
        admin: &AdminClient,
        charge_id: &str,
        expected_plan: &str,
    ) -> Result<Option<Subscription>, GraphqlError> {
        let id = if charge_id.starts_with("gid://") {
            charge_id.to_owned()
        } else if charge_id.bytes().all(|b| b.is_ascii_digit()) && !charge_id.is_empty() {
            format!("gid://shopify/AppSubscription/{charge_id}")
        } else {
            return Ok(None);
        };
        let query = r#"query ShopKitCharge($id: ID!) {
  node(id: $id) { ... on AppSubscription { id name status test trialDays currentPeriodEnd } }
}"#;
        let response = admin.graphql(query).variables(json!({ "id": id })).send().await?;
        let node = response.data["node"].clone();
        if node.is_null() {
            return Ok(None);
        }
        let subscription: Subscription = serde_json::from_value(node).map_err(|_| GraphqlError::BadResponse)?;
        Ok((subscription.status == "ACTIVE" && subscription.name == expected_plan).then_some(subscription))
    }

    /// Creates a one-time charge and returns `(confirmation_url, purchase_id)`.
    pub async fn create_one_time(
        admin: &AdminClient,
        name: &str,
        amount: &str,
        currency: &str,
        return_url: &str,
        test: bool,
    ) -> Result<(String, String), GraphqlError> {
        let mutation = r#"mutation ShopKitOneTime($name: String!, $price: MoneyInput!, $returnUrl: URL!, $test: Boolean) {
  appPurchaseOneTimeCreate(name: $name, price: $price, returnUrl: $returnUrl, test: $test) {
    confirmationUrl
    appPurchaseOneTime { id }
    userErrors { field message }
  }
}"#;
        let response = admin
            .graphql(mutation)
            .variables(json!({
                "name": name,
                "price": { "amount": amount, "currencyCode": currency },
                "returnUrl": return_url,
                "test": test,
            }))
            .send()
            .await?;
        let errors = response.user_errors("appPurchaseOneTimeCreate");
        if !errors.is_empty() {
            return Err(GraphqlError::Errors(Value::Array(errors)));
        }
        let result = &response.data["appPurchaseOneTimeCreate"];
        match (result["confirmationUrl"].as_str(), result["appPurchaseOneTime"]["id"].as_str()) {
            (Some(url), Some(id)) => Ok((url.to_owned(), id.to_owned())),
            _ => Err(GraphqlError::BadResponse),
        }
    }

    /// Checks a one-time charge after the merchant returns: fetched with this shop's
    /// token, it must be `ACTIVE` and named `expected_name`.
    pub async fn verify_one_time_return(
        admin: &AdminClient,
        charge_id: &str,
        expected_name: &str,
    ) -> Result<bool, GraphqlError> {
        let id = if charge_id.starts_with("gid://") {
            charge_id.to_owned()
        } else if !charge_id.is_empty() && charge_id.bytes().all(|b| b.is_ascii_digit()) {
            format!("gid://shopify/AppPurchaseOneTime/{charge_id}")
        } else {
            return Ok(false);
        };
        let query = r#"query ShopKitPurchase($id: ID!) {
  node(id: $id) { ... on AppPurchaseOneTime { id name status test } }
}"#;
        let response = admin.graphql(query).variables(json!({ "id": id })).send().await?;
        let node = &response.data["node"];
        Ok(node["status"] == "ACTIVE" && node["name"] == expected_name)
    }

    /// The usage line item of the shop's active subscription, if it has one.
    pub async fn usage_line_item(admin: &AdminClient) -> Result<Option<String>, GraphqlError> {
        let query = r#"query ShopKitUsageLine {
  currentAppInstallation { activeSubscriptions { status lineItems { id plan { pricingDetails { __typename } } } } }
}"#;
        let response = admin.graphql(query).send().await?;
        let subscriptions =
            response.data["currentAppInstallation"]["activeSubscriptions"].as_array().cloned().unwrap_or_default();
        Ok(subscriptions
            .iter()
            .filter(|s| s["status"] == "ACTIVE")
            .flat_map(|s| s["lineItems"].as_array().cloned().unwrap_or_default())
            .find(|item| item["plan"]["pricingDetails"]["__typename"] == "AppUsagePricing")
            .and_then(|item| item["id"].as_str().map(str::to_owned)))
    }

    /// Records usage against the shop's usage line item.
    pub async fn record_usage(
        admin: &AdminClient,
        line_item_id: &str,
        description: &str,
        amount: &str,
        currency: &str,
        idempotency_key: &str,
    ) -> Result<String, GraphqlError> {
        let mutation = r#"mutation ShopKitUsage($id: ID!, $description: String!, $price: MoneyInput!, $key: String) {
  appUsageRecordCreate(subscriptionLineItemId: $id, description: $description, price: $price, idempotencyKey: $key) {
    appUsageRecord { id }
    userErrors { field message }
  }
}"#;
        let response = admin
            .graphql(mutation)
            .variables(json!({
                "id": line_item_id,
                "description": description,
                "price": { "amount": amount, "currencyCode": currency },
                "key": idempotency_key,
            }))
            .send()
            .await?;
        let errors = response.user_errors("appUsageRecordCreate");
        if !errors.is_empty() {
            return Err(GraphqlError::Errors(Value::Array(errors)));
        }
        response.data["appUsageRecordCreate"]["appUsageRecord"]["id"]
            .as_str()
            .map(str::to_owned)
            .ok_or(GraphqlError::BadResponse)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn sub(name: &str, status: &str, test: bool) -> Subscription {
        Subscription {
            id: format!("gid://shopify/AppSubscription/{name}"),
            name: name.into(),
            status: status.into(),
            test,
            trial_days: None,
            current_period_end: None,
        }
    }

    #[test]
    fn plan_decisions() {
        let subs = vec![sub("Basic", "FROZEN", false), sub("Pro", "ACTIVE", true)];
        assert_eq!(decide(&subs, &["pro"], false), None, "test charge refused in production");
        assert_eq!(decide(&subs, &["pro"], true).unwrap().name, "Pro");
        assert_eq!(decide(&subs, &["basic"], true), None, "frozen is not active");
        assert_eq!(decide(&subs, &[], true).unwrap().name, "Pro");
    }

    #[test]
    fn stores_that_cannot_pay_get_test_charges() {
        let plan = |name: &str, dev: bool| ShopPlan {
            display_name: name.into(),
            partner_development: dev,
            shopify_plus: false,
        };
        assert!(plan("Development", true).forces_test_charges());
        assert!(plan("Staff", false).forces_test_charges(), "review stores are staff stores, not dev stores");
        assert!(plan("Shopify Plus Partner Sandbox", false).forces_test_charges());
        assert!(plan("Developer Preview", false).forces_test_charges());
        assert!(!plan("Basic", false).forces_test_charges());
        assert!(!plan("Shopify Plus", false).forces_test_charges());
        assert!(!plan("Trial", false).forces_test_charges(), "trial stores pay once they pick a plan");
    }

    #[test]
    fn frozen_plan_is_not_sent_to_the_pricing_page() {
        let page = || "https://pricing".to_owned();
        let frozen = vec![sub("Basic", "FROZEN", false)];
        assert!(matches!(classify(&frozen, &["basic"], false, page), PlanCheck::Frozen(s) if s.name == "Basic"));
        let mixed = vec![sub("Basic", "FROZEN", false), sub("Basic", "ACTIVE", false)];
        assert!(matches!(classify(&mixed, &["basic"], false, page), PlanCheck::Allowed(s) if s.status == "ACTIVE"));
        let expired = vec![sub("Basic", "EXPIRED", false), sub("Basic", "CANCELLED", false)];
        assert!(matches!(classify(&expired, &[], false, page), PlanCheck::ChoosePlan(url) if url == "https://pricing"));
        let lower = vec![sub("Basic", "active", false)];
        assert!(matches!(classify(&lower, &[], false, page), PlanCheck::Allowed(_)), "status case does not matter");
    }

    #[cfg(feature = "legacy-billing")]
    #[test]
    fn subscription_line_items_carry_the_discount() {
        use legacy::{Discount, Interval, Plan};
        use serde_json::json;
        let mut plan = Plan {
            name: "Pro".into(),
            amount: "20.00".into(),
            currency: "USD".into(),
            interval: Interval::Every30Days,
            trial_days: 0,
            usage: None,
            discount: None,
        };
        let plain = legacy::line_items(&plan);
        assert!(plain[0]["plan"]["appRecurringPricingDetails"].get("discount").is_none());

        plan.discount = Some(Discount::percent(25).for_intervals(3));
        let items = legacy::line_items(&plan);
        let discount = &items[0]["plan"]["appRecurringPricingDetails"]["discount"];
        assert_eq!(discount["value"]["percentage"], json!(0.25));
        assert_eq!(discount["durationLimitInIntervals"], json!(3));

        plan.discount = Some(Discount::amount("5.00"));
        let items = legacy::line_items(&plan);
        let discount = &items[0]["plan"]["appRecurringPricingDetails"]["discount"];
        assert_eq!(discount["value"]["amount"], json!("5.00"));
        assert!(discount.get("durationLimitInIntervals").is_none(), "no limit means every interval");

        assert_eq!(Discount::percent(250).value, legacy::DiscountValue::Percentage(1.0));
        assert_eq!(Discount::percent(10).for_intervals(0).intervals, Some(1));
    }

    #[test]
    fn return_state_round_trip() {
        let secret = crate::secret::Secret::new("s");
        let shop = ShopDomain::parse("cool.myshopify.com").unwrap();
        let state = sign_return_state(&secret, &shop, "Pro", 100);
        assert_eq!(verify_return_state(&[&secret], &state, 50), Some((shop.clone(), "Pro".to_owned())));
        assert_eq!(verify_return_state(&[&secret], &state, 100), None, "expired");
        let other = crate::secret::Secret::new("t");
        assert_eq!(verify_return_state(&[&other], &state, 50), None, "wrong key");
        let forged = sign_return_state(&other, &shop, "Enterprise", 100);
        assert_eq!(verify_return_state(&[&secret], &forged, 50), None, "forged plan");
    }

    #[test]
    fn free_access_rules() {
        let dev = ShopPlan { display_name: "Development".into(), partner_development: true, shopify_plus: false };
        let staff = ShopPlan { display_name: "Staff".into(), partner_development: false, shopify_plus: false };
        let rules = FreeAccess { development_stores: true, shop_plans: vec!["staff".into()] };
        assert!(rules.allows(&dev) && rules.allows(&staff));
        assert!(!FreeAccess::default().allows(&dev));
        assert!(!FreeAccess::default().is_enabled());
    }

    #[test]
    fn pricing_url() {
        let shop = ShopDomain::parse("cool.myshopify.com").unwrap();
        assert_eq!(
            pricing_page_url(&shop, "my-app"),
            "https://admin.shopify.com/store/cool/charges/my-app/pricing_plans"
        );
    }
}
