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
pub fn toml_snippet(api_version: &str, endpoint: &str) -> String {
    format!(
        r#"[webhooks]
api_version = "{api_version}"

[[webhooks.subscriptions]]
topics = ["app/uninstalled", "app/scopes_update"]
uri = "{endpoint}"

[[webhooks.subscriptions]]
compliance_topics = ["customers/data_request", "customers/redact", "shop/redact"]
uri = "{endpoint}"
"#
    )
}

/// Turns a topic such as `orders/create` into the GraphQL enum value `ORDERS_CREATE`.
pub fn topic_enum(topic: &str) -> String {
    topic.trim().replace(['/', '.'], "_").to_ascii_uppercase()
}

/// Subscribes one shop to `topics` over GraphQL, sending deliveries to `callback_url`.
///
/// Prefer app-wide subscriptions in `shopify.app.toml`; use this for topics only some
/// shops need. A topic the shop is already subscribed to at this URL counts as done.
/// Returns the topics that failed, with Shopify's message.
pub async fn register_subscriptions(
    admin: &crate::graphql::AdminClient,
    topics: &[String],
    callback_url: &str,
) -> Result<Vec<(String, String)>, crate::graphql::GraphqlError> {
    let mutation = r#"mutation ShopKitSubscribe($topic: WebhookSubscriptionTopic!, $sub: WebhookSubscriptionInput!) {
  webhookSubscriptionCreate(topic: $topic, webhookSubscription: $sub) {
    webhookSubscription { id }
    userErrors { field message }
  }
}"#;
    let mut failed = Vec::new();
    for topic in topics {
        let response = admin
            .graphql(mutation)
            .variables(serde_json::json!({
                "topic": topic_enum(topic),
                "sub": { "callbackUrl": callback_url, "format": "JSON" },
            }))
            .send()
            .await?;
        for error in response.user_errors("webhookSubscriptionCreate") {
            let message = error["message"].as_str().unwrap_or("unknown error").to_owned();
            if !message.to_ascii_lowercase().contains("already been taken") {
                failed.push((topic.clone(), message));
            }
        }
    }
    Ok(failed)
}

/// Adds storefront script tags over GraphQL (`scriptTagCreate`). Script tags are legacy:
/// they only run on vintage themes; use theme app extensions for Online Store 2.0.
/// Returns the sources that failed, with Shopify's message.
pub async fn register_script_tags(
    admin: &crate::graphql::AdminClient,
    sources: &[String],
) -> Result<Vec<(String, String)>, crate::graphql::GraphqlError> {
    let mutation = r#"mutation ShopKitScriptTag($input: ScriptTagInput!) {
  scriptTagCreate(input: $input) {
    scriptTag { id }
    userErrors { field message }
  }
}"#;
    let mut failed = Vec::new();
    for src in sources {
        let response = admin
            .graphql(mutation)
            .variables(serde_json::json!({ "input": { "src": src, "displayScope": "ONLINE_STORE", "cache": true } }))
            .send()
            .await?;
        for error in response.user_errors("scriptTagCreate") {
            failed.push((src.clone(), error["message"].as_str().unwrap_or("unknown error").to_owned()));
        }
    }
    Ok(failed)
}

#[cfg(test)]
mod topic_tests {
    #[test]
    fn topic_enums() {
        assert_eq!(super::topic_enum("orders/create"), "ORDERS_CREATE");
        assert_eq!(super::topic_enum("app_subscriptions/update"), "APP_SUBSCRIPTIONS_UPDATE");
    }
}
