//! Incoming webhooks: verification, parsing and deduplication.
//!
//! Sources:
//! - <https://shopify.dev/docs/apps/build/webhooks/verify-deliveries>
//! - <https://shopify.dev/docs/apps/build/webhooks/ignore-duplicates> — deduplicate on the
//!   webhook ID header; the event ID is shared by deliveries of one merchant action.
//! - <https://shopify.dev/docs/apps/build/compliance/privacy-law-compliance> — the three
//!   mandatory compliance topics.
//!
//! Shopify retries a failed delivery a limited number of times and then removes the
//! subscription, so handlers should answer quickly (within 5 seconds) and do the work
//! in a queued job.

use std::collections::HashSet;
use std::sync::Mutex;

use async_trait::async_trait;
use serde_json::Value;

use crate::config::AppConfig;
use crate::shop::ShopDomain;
use crate::signatures::{SignatureError, verify_webhook};
use crate::tokens::StoreError;

/// Topic names ShopKit handles itself or that every app must support.
pub mod topics {
    /// The app was uninstalled.
    pub const APP_UNINSTALLED: &str = "app/uninstalled";
    /// The app's granted scopes changed.
    pub const APP_SCOPES_UPDATE: &str = "app/scopes_update";
    /// A customer asked to see their data. Mandatory.
    pub const CUSTOMERS_DATA_REQUEST: &str = "customers/data_request";
    /// A customer asked for their data to be deleted. Mandatory.
    pub const CUSTOMERS_REDACT: &str = "customers/redact";
    /// Delete a shop's data, sent 48 hours after uninstall. Mandatory.
    pub const SHOP_REDACT: &str = "shop/redact";
    /// A bulk operation finished.
    pub const BULK_OPERATIONS_FINISH: &str = "bulk_operations/finish";
    /// The app's subscription changed.
    pub const APP_SUBSCRIPTIONS_UPDATE: &str = "app_subscriptions/update";

    /// The three privacy topics every public app must handle.
    pub const COMPLIANCE: [&str; 3] = [CUSTOMERS_DATA_REQUEST, CUSTOMERS_REDACT, SHOP_REDACT];
}

/// Why a delivery was refused.
#[derive(Debug, thiserror::Error)]
pub enum WebhookError {
    /// The HMAC is missing or wrong. Answer 401.
    #[error(transparent)]
    Signature(#[from] SignatureError),
    /// A required header is missing or the shop domain is not valid. Answer 400.
    #[error("the webhook is missing the `{0}` header or it is invalid")]
    BadHeader(&'static str),
    /// The body is not JSON. Answer 400.
    #[error("the webhook body is not valid JSON")]
    BadBody,
}

/// The headers of a delivery, read case-insensitively by the caller.
#[derive(Debug, Clone, Default)]
pub struct WebhookHeaders {
    /// `X-Shopify-Hmac-Sha256`.
    pub hmac: Option<String>,
    /// `X-Shopify-Topic`.
    pub topic: Option<String>,
    /// `X-Shopify-Shop-Domain`.
    pub shop_domain: Option<String>,
    /// `X-Shopify-Webhook-Id` (or `Webhook-Id`).
    pub webhook_id: Option<String>,
    /// `X-Shopify-Event-Id`.
    pub event_id: Option<String>,
    /// `X-Shopify-API-Version`.
    pub api_version: Option<String>,
    /// `X-Shopify-Triggered-At`.
    pub triggered_at: Option<String>,
}

impl WebhookHeaders {
    /// Reads the headers with a case-insensitive lookup function.
    pub fn read(get: impl Fn(&str) -> Option<String>) -> Self {
        Self {
            hmac: get("x-shopify-hmac-sha256"),
            topic: get("x-shopify-topic"),
            shop_domain: get("x-shopify-shop-domain"),
            webhook_id: get("x-shopify-webhook-id").or_else(|| get("webhook-id")),
            event_id: get("x-shopify-event-id"),
            api_version: get("x-shopify-api-version"),
            triggered_at: get("x-shopify-triggered-at"),
        }
    }
}

/// A delivery whose signature checked out.
#[derive(Debug, Clone)]
pub struct VerifiedWebhook {
    /// The topic, such as `orders/create`.
    pub topic: String,
    /// The shop it is about.
    pub shop: ShopDomain,
    /// The unique delivery ID. Use it to ignore duplicates.
    pub webhook_id: String,
    /// The event ID, shared by deliveries caused by one merchant action.
    pub event_id: Option<String>,
    /// The API version of the payload.
    pub api_version: Option<String>,
    /// When the event happened, as Shopify sent it.
    pub triggered_at: Option<String>,
    /// The JSON payload.
    pub payload: Value,
}

/// Verifies a delivery. `body` must be the raw bytes as received.
pub fn verify_delivery(
    config: &AppConfig,
    headers: &WebhookHeaders,
    body: &[u8],
) -> Result<VerifiedWebhook, WebhookError> {
    verify_webhook(&config.signing_secrets(), body, headers.hmac.as_deref())?;
    let topic = headers.topic.clone().filter(|t| !t.is_empty()).ok_or(WebhookError::BadHeader("X-Shopify-Topic"))?;
    let shop = headers
        .shop_domain
        .as_deref()
        .and_then(|s| ShopDomain::parse(s).ok())
        .ok_or(WebhookError::BadHeader("X-Shopify-Shop-Domain"))?;
    let webhook_id = headers
        .webhook_id
        .clone()
        .filter(|id| !id.is_empty())
        .ok_or(WebhookError::BadHeader("X-Shopify-Webhook-Id"))?;
    let payload =
        if body.is_empty() { Value::Null } else { serde_json::from_slice(body).map_err(|_| WebhookError::BadBody)? };
    Ok(VerifiedWebhook {
        topic,
        shop,
        webhook_id,
        event_id: headers.event_id.clone(),
        api_version: headers.api_version.clone(),
        triggered_at: headers.triggered_at.clone(),
        payload,
    })
}

/// Whether a delivery is new.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Receipt {
    /// First time this webhook ID was seen. Process it.
    New,
    /// Already received. Answer 200 and do nothing.
    Duplicate,
}

/// Remembers which webhook IDs were received.
#[async_trait]
pub trait ReceiptStore: Send + Sync + std::fmt::Debug {
    /// Records a delivery, atomically. Must return `Duplicate` when the ID exists.
    async fn record(&self, webhook: &VerifiedWebhook) -> Result<Receipt, StoreError>;
}

/// An in-memory receipt store, for tests.
#[derive(Debug, Default)]
pub struct MemoryReceiptStore(Mutex<HashSet<String>>);

#[async_trait]
impl ReceiptStore for MemoryReceiptStore {
    async fn record(&self, webhook: &VerifiedWebhook) -> Result<Receipt, StoreError> {
        let mut seen = self.0.lock().map_err(|_| StoreError::msg("poisoned"))?;
        Ok(if seen.insert(webhook.webhook_id.clone()) { Receipt::New } else { Receipt::Duplicate })
    }
}

/// The `shopify.app.toml` webhook section ShopKit expects, for a given endpoint path.
///
/// Same as [`toml_snippet_for`] with no handled topics.
pub fn toml_snippet(api_version: &str, endpoint: &str) -> String {
    toml_snippet_for(api_version, endpoint, std::iter::empty::<&str>())
}

/// The topics every app should subscribe to in `shopify.app.toml`, besides the
/// compliance topics: Shopify sends them only to apps that ask.
pub const APP_TOML_TOPICS: [&str; 3] =
    [topics::APP_UNINSTALLED, topics::APP_SCOPES_UPDATE, topics::APP_SUBSCRIPTIONS_UPDATE];

/// The `shopify.app.toml` webhook section for an app that handles `handled` topics.
///
/// One `[[webhooks.subscriptions]]` block lists [`APP_TOML_TOPICS`] plus every handled
/// topic (sorted, without duplicates); a second lists the three compliance topics. Both
/// point at `endpoint`, such as `/api/shopkit/webhooks` (the Shopify CLI accepts a path
/// relative to `application_url`) or a full URL. Leave out topics you subscribe per shop.
pub fn toml_snippet_for<'a>(api_version: &str, endpoint: &str, handled: impl IntoIterator<Item = &'a str>) -> String {
    let mut extra: Vec<String> = handled
        .into_iter()
        .map(|t| t.trim().to_ascii_lowercase())
        .filter(|t| {
            !t.is_empty() && !topics::COMPLIANCE.contains(&t.as_str()) && !APP_TOML_TOPICS.contains(&t.as_str())
        })
        .collect();
    extra.sort();
    extra.dedup();
    let list =
        |topics: &mut dyn Iterator<Item = &str>| topics.map(|t| format!("\"{t}\"")).collect::<Vec<_>>().join(", ");
    let topics = list(&mut APP_TOML_TOPICS.into_iter().chain(extra.iter().map(String::as_str)));
    let compliance = list(&mut topics::COMPLIANCE.into_iter());
    format!(
        r#"[webhooks]
api_version = "{api_version}"

[[webhooks.subscriptions]]
topics = [{topics}]
uri = "{endpoint}"

[[webhooks.subscriptions]]
compliance_topics = [{compliance}]
uri = "{endpoint}"
"#
    )
}

/// Whether `topic` looks like a webhook topic: lowercase words joined by one `/` (such
/// as `orders/create`) or one `.` (such as `customer.tags_added`).
pub fn is_valid_topic(topic: &str) -> bool {
    let word = |w: &str| {
        w.starts_with(|c: char| c.is_ascii_lowercase())
            && w.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    };
    match topic.split_once(['/', '.']) {
        Some((resource, event)) => word(resource) && word(event),
        None => false,
    }
}

/// One per-shop webhook subscription: a topic and the optional settings Shopify's
/// `webhookSubscriptionCreate` accepts.
///
/// ```
/// use shopkit_core::webhooks::WebhookSubscription;
///
/// let sub = WebhookSubscription::new("products/update")
///     .filter("vendor:Acme")
///     .include_fields(["id", "title", "updated_at"])
///     .metafield_namespaces(["custom"]);
/// let to_pubsub = WebhookSubscription::new("orders/create").uri("pubsub://my-project:shopify-orders");
/// # let _ = (sub, to_pubsub);
/// ```
///
/// Source: <https://shopify.dev/docs/api/admin-graphql/2026-10/input-objects/WebhookSubscriptionInput>
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct WebhookSubscription {
    /// The topic, such as `orders/create`.
    pub topic: String,
    /// Where Shopify delivers, instead of ShopKit's endpoint: a Google Pub/Sub topic
    /// (`pubsub://<project-id>:<topic-id>`), an Amazon EventBridge event source ARN
    /// (`arn:aws:events:<region>::event-source/aws.partner/shopify.com/<app-id>/<name>`)
    /// or another HTTPS URL. ShopKit's handlers never see those deliveries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uri: Option<String>,
    /// Only deliver events that match this search-syntax filter, such as `vendor:Acme`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<String>,
    /// Only send these payload fields. Empty means every field.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub include_fields: Vec<String>,
    /// Add the metafields in these namespaces to the payload.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub metafield_namespaces: Vec<String>,
}

impl WebhookSubscription {
    /// A subscription to `topic` with no options.
    pub fn new(topic: impl Into<String>) -> Self {
        Self { topic: topic.into().trim().to_owned(), ..Self::default() }
    }

    /// Delivers to a Pub/Sub topic, an EventBridge ARN or another HTTPS URL instead of
    /// ShopKit's endpoint.
    pub fn uri(mut self, uri: impl Into<String>) -> Self {
        self.uri = Some(uri.into());
        self
    }

    /// Only delivers events that match a search-syntax filter.
    pub fn filter(mut self, filter: impl Into<String>) -> Self {
        self.filter = Some(filter.into());
        self
    }

    /// Only sends these payload fields.
    pub fn include_fields<I, S>(mut self, fields: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.include_fields = fields.into_iter().map(Into::into).collect();
        self
    }

    /// Adds the metafields in these namespaces to the payload.
    pub fn metafield_namespaces<I, S>(mut self, namespaces: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.metafield_namespaces = namespaces.into_iter().map(Into::into).collect();
        self
    }

    /// Whether any option besides the topic is set.
    pub fn has_options(&self) -> bool {
        self.uri.is_some()
            || self.filter.is_some()
            || !self.include_fields.is_empty()
            || !self.metafield_namespaces.is_empty()
    }

    /// The string form that `From<String>` reads back: the bare topic, or JSON when an
    /// option is set.
    pub fn to_spec(&self) -> String {
        if self.has_options() {
            serde_json::to_string(self).unwrap_or_else(|_| self.topic.clone())
        } else {
            self.topic.clone()
        }
    }

    /// The `WebhookSubscriptionInput` for this subscription; `callback_url` is used when
    /// no `uri` is set.
    pub fn input(&self, callback_url: &str) -> Value {
        let mut input = serde_json::json!({ "uri": self.uri.as_deref().unwrap_or(callback_url), "format": "JSON" });
        if let Some(filter) = &self.filter {
            input["filter"] = Value::from(filter.as_str());
        }
        if !self.include_fields.is_empty() {
            input["includeFields"] = Value::from(self.include_fields.clone());
        }
        if !self.metafield_namespaces.is_empty() {
            input["metafieldNamespaces"] = Value::from(self.metafield_namespaces.clone());
        }
        input
    }
}

impl From<&str> for WebhookSubscription {
    fn from(topic: &str) -> Self {
        Self::from(topic.to_owned())
    }
}

/// A topic, or the JSON written by [`WebhookSubscription::to_spec`].
impl From<String> for WebhookSubscription {
    fn from(spec: String) -> Self {
        if spec.trim_start().starts_with('{')
            && let Ok(subscription) = serde_json::from_str::<WebhookSubscription>(&spec)
        {
            return Self { topic: subscription.topic.trim().to_owned(), ..subscription };
        }
        Self::new(spec)
    }
}

impl From<&String> for WebhookSubscription {
    fn from(spec: &String) -> Self {
        Self::from(spec.clone())
    }
}

/// Turns a topic such as `orders/create` into the GraphQL enum value `ORDERS_CREATE`.
pub fn topic_enum(topic: &str) -> String {
    topic.trim().replace(['/', '.'], "_").to_ascii_uppercase()
}

/// Reads `X-Shopify-Triggered-At` (RFC 3339, such as `2026-12-05T10:15:30.123Z` or with
/// a `+05:00` offset) as unix seconds. `None` if it is not a timestamp.
pub fn parse_triggered_at(value: &str) -> Option<i64> {
    let value = value.trim();
    let (date, rest) = value.split_once(['T', 't', ' '])?;
    let mut date_parts = date.splitn(3, '-');
    let year: i64 = date_parts.next()?.parse().ok()?;
    let month: i64 = date_parts.next()?.parse().ok()?;
    let day: i64 = date_parts.next()?.parse().ok()?;
    let offset_at = rest.find(['Z', 'z', '+', '-']).unwrap_or(rest.len());
    let (time, zone) = rest.split_at(offset_at);
    let mut time_parts = time.splitn(3, ':');
    let hour: i64 = time_parts.next()?.parse().ok()?;
    let minute: i64 = time_parts.next()?.parse().ok()?;
    let second: i64 = time_parts.next().unwrap_or("0").split('.').next()?.parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    let offset = match zone {
        "" | "Z" | "z" => 0,
        _ => {
            let sign = if zone.starts_with('-') { -1 } else { 1 };
            let (h, m) = zone[1..].split_once(':').unwrap_or((&zone[1..], "0"));
            sign * (h.parse::<i64>().ok()? * 3600 + m.parse::<i64>().ok()? * 60)
        }
    };
    // Days from the civil date (Howard Hinnant's algorithm).
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + hour * 3600 + minute * 60 + second - offset)
}

/// Subscribes one shop to `subscriptions` over GraphQL, sending deliveries to
/// `callback_url` unless a subscription has its own `uri`.
///
/// Takes topics (`&["orders/create".to_owned()]`) or [`WebhookSubscription`]s with
/// options. Prefer app-wide subscriptions in `shopify.app.toml`; use this for topics only
/// some shops need. A topic the shop is already subscribed to at this URL counts as done.
/// A subscription that still points at the same webhook path on another host (the app
/// moved, or a dev tunnel changed) is updated to `callback_url` instead of adding a
/// second one. Returns the topics that failed, with Shopify's message. A topic counts as failed when
/// Shopify returns `userErrors`, returns no subscription, or the request itself fails;
/// the other topics are still tried.
pub async fn register_subscriptions<S>(
    admin: &crate::graphql::AdminClient,
    subscriptions: &[S],
    callback_url: &str,
) -> Result<Vec<(String, String)>, crate::graphql::GraphqlError>
where
    S: Clone + Into<WebhookSubscription>,
{
    let mutation = r#"mutation ShopKitSubscribe($topic: WebhookSubscriptionTopic!, $sub: WebhookSubscriptionInput!) {
  webhookSubscriptionCreate(topic: $topic, webhookSubscription: $sub) {
    webhookSubscription { id }
    userErrors { field message }
  }
}"#;
    let update = r#"mutation ShopKitResubscribe($id: ID!, $sub: WebhookSubscriptionInput!) {
  webhookSubscriptionUpdate(id: $id, webhookSubscription: $sub) {
    webhookSubscription { id }
    userErrors { field message }
  }
}"#;
    let subscriptions: Vec<WebhookSubscription> = subscriptions.iter().cloned().map(Into::into).collect();
    let existing = match existing_subscriptions(admin, &subscriptions).await {
        Ok(existing) => existing,
        Err(error) => {
            tracing::warn!(%error, "could not list webhook subscriptions; creating them");
            Vec::new()
        }
    };
    let mut failed = Vec::new();
    let mut request_failures = 0;
    let mut last_error = None;
    for subscription in &subscriptions {
        let topic = &subscription.topic;
        let target = subscription.uri.as_deref().unwrap_or(callback_url);
        let same_topic = |s: &&(String, String, String)| s.1 == topic_enum(topic);
        if existing.iter().filter(same_topic).any(|s| s.2 == target) {
            continue;
        }
        // Only subscriptions to ShopKit's own endpoint follow the app to a new host.
        let moved = subscription
            .uri
            .is_none()
            .then(|| existing.iter().filter(same_topic).find(|s| same_path(&s.2, callback_url)))
            .flatten();
        let (operation, request) = match moved {
            Some((id, _, _)) => (
                "webhookSubscriptionUpdate",
                admin
                    .graphql(update)
                    .variables(serde_json::json!({ "id": id, "sub": subscription.input(callback_url) })),
            ),
            None => (
                "webhookSubscriptionCreate",
                admin.graphql(mutation).variables(serde_json::json!({
                    "topic": topic_enum(topic),
                    "sub": subscription.input(callback_url),
                })),
            ),
        };
        let response = match request.send().await {
            Ok(response) => response,
            Err(error) => {
                failed.push((topic.clone(), error.to_string()));
                request_failures += 1;
                last_error = Some(error);
                continue;
            }
        };
        let errors = response.user_errors(operation);
        if !errors.is_empty() {
            for error in errors {
                let message = error["message"].as_str().unwrap_or("unknown error").to_owned();
                if !message.to_ascii_lowercase().contains("already been taken") {
                    failed.push((topic.clone(), message));
                }
            }
        } else if response.data[operation]["webhookSubscription"]["id"].as_str().is_none() {
            failed.push((topic.clone(), "Shopify returned no subscription".to_owned()));
        }
    }
    // Every request failed (Shopify unreachable, token revoked): report that instead.
    match last_error {
        Some(error) if request_failures == subscriptions.len() => Err(error),
        _ => Ok(failed),
    }
}

/// The shop's subscriptions to `subscriptions`' topics, as `(id, topic enum, uri)`.
async fn existing_subscriptions(
    admin: &crate::graphql::AdminClient,
    subscriptions: &[WebhookSubscription],
) -> Result<Vec<(String, String, String)>, crate::graphql::GraphqlError> {
    let query = r#"query ShopKitSubscriptions($topics: [WebhookSubscriptionTopic!], $after: String) {
  webhookSubscriptions(first: 100, topics: $topics, after: $after) {
    nodes { id topic uri }
    pageInfo { hasNextPage endCursor }
  }
}"#;
    let topics: Vec<String> = subscriptions.iter().map(|s| topic_enum(&s.topic)).collect();
    let mut found = Vec::new();
    let mut after = Value::Null;
    loop {
        let response =
            admin.graphql(query).variables(serde_json::json!({ "topics": topics, "after": after })).send().await?;
        let page = &response.data["webhookSubscriptions"];
        found.extend(page["nodes"].as_array().into_iter().flatten().filter_map(|node| {
            Some((
                node["id"].as_str()?.to_owned(),
                node["topic"].as_str()?.to_owned(),
                node["uri"].as_str()?.to_owned(),
            ))
        }));
        if page["pageInfo"]["hasNextPage"].as_bool() != Some(true) {
            return Ok(found);
        }
        after = page["pageInfo"]["endCursor"].clone();
    }
}

/// Whether two HTTPS URLs have the same path, whatever their host.
fn same_path(a: &str, b: &str) -> bool {
    let path = |url: &str| url.strip_prefix("https://").and_then(|rest| rest.find('/').map(|i| rest[i..].to_owned()));
    matches!((path(a), path(b)), (Some(a), Some(b)) if a == b)
}

/// Deletes the app's storefront script tags from one shop and returns how many it
/// removed. Shopify stopped accepting new script tags on October 1, 2026 and stops
/// running the old ones on March 1, 2027; stores still carrying an app's script tags
/// show merchants a warning when they install it. Move the script to a theme app
/// extension (app embed) or a web pixel, then run this for every shop.
pub async fn remove_script_tags(admin: &crate::graphql::AdminClient) -> Result<usize, crate::graphql::GraphqlError> {
    let list = r#"query ShopKitScriptTags($after: String) {
  scriptTags(first: 100, after: $after) { nodes { id } pageInfo { hasNextPage endCursor } }
}"#;
    let delete = r#"mutation ShopKitScriptTagDelete($id: ID!) {
  scriptTagDelete(id: $id) { deletedScriptTagId userErrors { field message } }
}"#;
    let mut ids = Vec::new();
    let mut after = serde_json::Value::Null;
    loop {
        let response = admin.graphql(list).variables(serde_json::json!({ "after": after })).send().await?;
        let page = &response.data["scriptTags"];
        ids.extend(page["nodes"].as_array().into_iter().flatten().filter_map(|n| n["id"].as_str().map(str::to_owned)));
        if page["pageInfo"]["hasNextPage"].as_bool() != Some(true) {
            break;
        }
        after = page["pageInfo"]["endCursor"].clone();
    }
    let mut removed = 0;
    for id in ids {
        let response = admin.graphql(delete).variables(serde_json::json!({ "id": id })).send().await?;
        if response.data["scriptTagDelete"]["deletedScriptTagId"].is_string() {
            removed += 1;
        } else {
            tracing::warn!(%id, errors = %serde_json::Value::Array(response.user_errors("scriptTagDelete")), "could not delete a script tag");
        }
    }
    Ok(removed)
}

#[cfg(test)]
mod topic_tests {
    #[test]
    fn topic_enums() {
        assert_eq!(super::topic_enum("orders/create"), "ORDERS_CREATE");
        assert_eq!(super::topic_enum("app_subscriptions/update"), "APP_SUBSCRIPTIONS_UPDATE");
    }

    #[test]
    fn toml_snippet_lists_app_handled_and_compliance_topics() {
        let toml = super::toml_snippet_for(
            "2026-10",
            "/api/shopkit/webhooks",
            ["products/update", "orders/create", "customers/redact", "app/uninstalled", "Orders/Create", " "],
        );
        assert!(
            toml.contains(
                r#"topics = ["app/uninstalled", "app/scopes_update", "app_subscriptions/update", "orders/create", "products/update"]"#
            ),
            "{toml}"
        );
        assert!(
            toml.contains(r#"compliance_topics = ["customers/data_request", "customers/redact", "shop/redact"]"#),
            "{toml}"
        );
        assert_eq!(toml.matches(r#"uri = "/api/shopkit/webhooks""#).count(), 2, "{toml}");
        assert!(toml.contains(r#"api_version = "2026-10""#));
        // Without handled topics it is the base block.
        assert!(
            super::toml_snippet("2026-10", "/x")
                .contains(r#"topics = ["app/uninstalled", "app/scopes_update", "app_subscriptions/update"]"#)
        );
    }

    #[test]
    fn topics_are_validated() {
        for good in ["orders/create", "app_subscriptions/update", "customer.tags_added", "bulk_operations/finish"] {
            assert!(super::is_valid_topic(good), "{good}");
        }
        for bad in
            ["", "orders", "ORDERS_CREATE", "orders/create/x", "orders/", "/create", "orders create", "1orders/create"]
        {
            assert!(!super::is_valid_topic(bad), "{bad}");
        }
    }

    #[test]
    fn subscriptions_carry_options_into_the_input() {
        use super::WebhookSubscription;
        let plain = WebhookSubscription::from("orders/create");
        assert!(!plain.has_options());
        assert_eq!(plain.to_spec(), "orders/create");
        assert_eq!(
            plain.input("https://app.example/api/shopkit/webhooks"),
            serde_json::json!({ "uri": "https://app.example/api/shopkit/webhooks", "format": "JSON" })
        );

        let sub = WebhookSubscription::new("products/update")
            .filter("vendor:Acme")
            .include_fields(["id", "title"])
            .metafield_namespaces(["custom"])
            .uri("pubsub://my-project:shopify");
        assert_eq!(
            sub.input("https://ignored"),
            serde_json::json!({
                "uri": "pubsub://my-project:shopify",
                "format": "JSON",
                "filter": "vendor:Acme",
                "includeFields": ["id", "title"],
                "metafieldNamespaces": ["custom"],
            })
        );
        // The string form round-trips.
        assert_eq!(WebhookSubscription::from(sub.to_spec()), sub);
        let arn = "arn:aws:events:us-east-1::event-source/aws.partner/shopify.com/1/orders";
        let to_aws = WebhookSubscription::new("orders/create").uri(arn);
        assert_eq!(WebhookSubscription::from(to_aws.to_spec()).input("https://x")["uri"], arn);
    }
}

#[cfg(test)]
mod tests {
    use super::parse_triggered_at;

    #[test]
    fn triggered_at_is_read_as_unix_seconds() {
        assert_eq!(parse_triggered_at("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_triggered_at("2026-12-05T10:15:30Z"), Some(1_796_465_730));
        assert_eq!(parse_triggered_at("2026-12-05T10:15:30.987654Z"), Some(1_796_465_730), "fractions are dropped");
        assert_eq!(parse_triggered_at("2026-12-05T15:15:30+05:00"), Some(1_796_465_730));
        assert_eq!(parse_triggered_at("2026-12-05T05:15:30-05:00"), Some(1_796_465_730));
        assert_eq!(parse_triggered_at("2024-02-29T00:00:00Z"), Some(1_709_164_800), "leap day");
        assert_eq!(parse_triggered_at("not a date"), None);
        assert_eq!(parse_triggered_at("2026-13-05T10:15:30Z"), None);
        assert_eq!(parse_triggered_at(""), None);
    }
}
