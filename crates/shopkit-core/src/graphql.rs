//! A small GraphQL Admin API client that respects Shopify's cost-based rate limits.
//!
//! Sources:
//! - <https://shopify.dev/docs/api/admin-graphql> (endpoint and `X-Shopify-Access-Token`)
//! - <https://shopify.dev/docs/api/usage/limits> (`extensions.cost.throttleStatus`, leaky bucket)
//!
//! An `AdminClient` can only be made from a shop whose identity ShopKit has already
//! established (a verified session token, a verified webhook, or a stored install), so
//! request input can never pick which shop's token is used.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::manager::{TokenError, TokenManager};
use crate::shop::ShopDomain;

/// Why a GraphQL call failed.
#[derive(Debug, thiserror::Error)]
pub enum GraphqlError {
    /// No usable token.
    #[error(transparent)]
    Token(#[from] TokenError),
    /// The request did not complete.
    #[error("could not reach the Admin API: {0}")]
    Transport(String),
    /// Shopify answered 401 even after a refresh.
    #[error("the Admin API rejected the access token")]
    Unauthorized,
    /// Shopify answered 403: a missing scope, or the server is not on the app's IP allowlist.
    #[error("the Admin API refused the request (missing scope or IP allowlist)")]
    Forbidden,
    /// Still throttled after the allowed retries.
    #[error("the Admin API kept throttling the request")]
    Throttled,
    /// Another HTTP status.
    #[error("the Admin API answered {0}")]
    Http(u16),
    /// The response had top-level `errors`.
    #[error("the Admin API returned errors: {0}")]
    Errors(Value),
    /// The response could not be read.
    #[error("the Admin API returned an unexpected response")]
    BadResponse,
}

/// A successful response.
#[derive(Debug, Clone)]
pub struct GraphqlResponse {
    /// The `data` object.
    pub data: Value,
    /// The `extensions` object, including `cost`.
    pub extensions: Value,
}

impl GraphqlResponse {
    /// `userErrors` found at `data.<mutation>.userErrors`, if any.
    pub fn user_errors(&self, mutation: &str) -> Vec<Value> {
        self.data.get(mutation).and_then(|m| m.get("userErrors")).and_then(Value::as_array).cloned().unwrap_or_default()
    }
}

#[derive(Debug, Clone, Copy)]
struct Bucket {
    available: f64,
    maximum: f64,
    restore_rate: f64,
    seen_at: Instant,
}

impl Bucket {
    fn projected(&self, now: Instant) -> f64 {
        (self.available + now.duration_since(self.seen_at).as_secs_f64() * self.restore_rate).min(self.maximum)
    }
}

/// Per-shop throttle state, shared by every client in the process.
#[derive(Debug, Default, Clone)]
pub struct Throttle {
    buckets: Arc<Mutex<HashMap<ShopDomain, Bucket>>>,
}

impl Throttle {
    fn wait_before(&self, shop: &ShopDomain, cost: f64) -> Option<Duration> {
        let buckets = self.buckets.lock().unwrap_or_else(|p| p.into_inner());
        let bucket = buckets.get(shop)?;
        let available = bucket.projected(Instant::now());
        if available >= cost || bucket.restore_rate <= 0.0 {
            return None;
        }
        Some(Duration::from_secs_f64(((cost - available) / bucket.restore_rate).min(30.0)))
    }

    fn record(&self, shop: &ShopDomain, status: &Value) {
        let (Some(available), Some(maximum), Some(restore_rate)) = (
            status.get("currentlyAvailable").and_then(Value::as_f64),
            status.get("maximumAvailable").and_then(Value::as_f64),
            status.get("restoreRate").and_then(Value::as_f64),
        ) else {
            return;
        };
        let mut buckets = self.buckets.lock().unwrap_or_else(|p| p.into_inner());
        buckets.insert(shop.clone(), Bucket { available, maximum, restore_rate, seen_at: Instant::now() });
    }
}

#[derive(Deserialize)]
struct RawResponse {
    data: Option<Value>,
    errors: Option<Value>,
    #[serde(default)]
    extensions: Value,
}

/// A GraphQL Admin API client for one shop.
#[derive(Debug, Clone)]
pub struct AdminClient {
    shop: ShopDomain,
    manager: TokenManager,
    http: reqwest::Client,
    throttle: Throttle,
    max_retries: u32,
}

impl AdminClient {
    /// A client for a shop whose identity was established by ShopKit. Use the
    /// framework integration's extractors (`VerifiedShop`, webhook context, installed
    /// shop) rather than calling this with request input.
    pub fn for_established_shop(
        shop: ShopDomain,
        manager: TokenManager,
        http: reqwest::Client,
        throttle: Throttle,
    ) -> Self {
        Self { shop, manager, http, throttle, max_retries: 3 }
    }

    /// The shop this client talks to.
    pub fn shop(&self) -> &ShopDomain {
        &self.shop
    }

    pub(crate) fn manager(&self) -> &TokenManager {
        &self.manager
    }

    pub(crate) fn http(&self) -> &reqwest::Client {
        &self.http
    }

    /// The shop's current offline token. Use it only for tools that need the raw token,
    /// such as a third-party SDK; prefer [`AdminClient::graphql`] and [`AdminClient::rest`].
    pub async fn access_token(&self) -> Result<crate::secret::Secret, TokenError> {
        Ok(self.manager.fresh_offline(&self.shop).await?.access_token)
    }

    /// Starts a query or mutation.
    pub fn graphql(&self, query: impl Into<String>) -> GraphqlRequest<'_> {
        GraphqlRequest { client: self, query: query.into(), variables: Value::Null, estimated_cost: 50.0 }
    }

    async fn send(&self, body: &Value, estimated_cost: f64) -> Result<GraphqlResponse, GraphqlError> {
        let config = self.manager.config();
        let mut url = config.shop_base(&self.shop);
        url.set_path(&format!("/admin/api/{}/graphql.json", config.api_version));

        let mut token = self.manager.fresh_offline(&self.shop).await?;
        let mut refreshed = false;
        let mut throttled_attempts = 0;
        let mut server_attempts = 0;

        loop {
            if let Some(wait) = self.throttle.wait_before(&self.shop, estimated_cost) {
                tokio::time::sleep(wait).await;
            }
            let mut request =
                self.http.post(url.clone()).header("X-Shopify-Access-Token", token.access_token.expose()).json(body);
            if config.shop_base_override.is_some() {
                request = request.header("x-shopkit-shop", self.shop.as_str());
            }
            let response = request.send().await.map_err(|e| GraphqlError::Transport(e.without_url().to_string()))?;
            let status = response.status().as_u16();

            match status {
                401 if !refreshed => {
                    refreshed = true;
                    token = self.manager.refresh(&self.shop, Some(token.version)).await?;
                    continue;
                }
                401 => return Err(GraphqlError::Unauthorized),
                403 => return Err(GraphqlError::Forbidden),
                429 if throttled_attempts < self.max_retries => {
                    throttled_attempts += 1;
                    let retry_after = response
                        .headers()
                        .get("retry-after")
                        .and_then(|v| v.to_str().ok())
                        .and_then(|v| v.parse::<f64>().ok())
                        .unwrap_or(1.0);
                    tokio::time::sleep(Duration::from_secs_f64(retry_after.clamp(0.1, 30.0))).await;
                    continue;
                }
                429 => return Err(GraphqlError::Throttled),
                500 | 502 | 503 | 504 if server_attempts < 2 => {
                    server_attempts += 1;
                    tokio::time::sleep(Duration::from_millis(500 * server_attempts)).await;
                    continue;
                }
                s if !(200..300).contains(&s) => return Err(GraphqlError::Http(s)),
                _ => {}
            }

            let raw: RawResponse = response.json().await.map_err(|_| GraphqlError::BadResponse)?;
            if let Some(status) = raw.extensions.get("cost").and_then(|c| c.get("throttleStatus")) {
                self.throttle.record(&self.shop, status);
            }
            if let Some(errors) = raw.errors.filter(|e| !e.is_null()) {
                let throttled =
                    errors.as_array().is_some_and(|list| list.iter().any(|e| e["extensions"]["code"] == "THROTTLED"));
                if throttled && throttled_attempts < self.max_retries {
                    throttled_attempts += 1;
                    let wait = throttle_wait(&raw.extensions).unwrap_or(Duration::from_secs(1));
                    tokio::time::sleep(wait).await;
                    continue;
                }
                if throttled {
                    return Err(GraphqlError::Throttled);
                }
                return Err(GraphqlError::Errors(errors));
            }
            return Ok(GraphqlResponse { data: raw.data.unwrap_or(Value::Null), extensions: raw.extensions });
        }
    }

    /// Starts a bulk query and returns the bulk operation's ID. Shopify sends the
    /// `bulk_operations/finish` webhook when it is done; then call [`AdminClient::bulk_result_url`].
    pub async fn start_bulk_query(&self, query: &str) -> Result<String, GraphqlError> {
        let mutation = r#"mutation Bulk($query: String!) {
  bulkOperationRunQuery(query: $query) {
    bulkOperation { id status }
    userErrors { field message }
  }
}"#;
        let response = self.graphql(mutation).variables(json!({ "query": query })).send().await?;
        let errors = response.user_errors("bulkOperationRunQuery");
        if !errors.is_empty() {
            return Err(GraphqlError::Errors(Value::Array(errors)));
        }
        response.data["bulkOperationRunQuery"]["bulkOperation"]["id"]
            .as_str()
            .map(str::to_owned)
            .ok_or(GraphqlError::BadResponse)
    }

    /// The JSONL download URL of a finished bulk operation, or `None` while it is still
    /// running or when it produced no rows.
    pub async fn bulk_result_url(&self, operation_id: &str) -> Result<Option<String>, GraphqlError> {
        let query = r#"query BulkStatus($id: ID!) {
  node(id: $id) { ... on BulkOperation { status url partialDataUrl } }
}"#;
        let response = self.graphql(query).variables(json!({ "id": operation_id })).send().await?;
        let node = &response.data["node"];
        if node["status"] != "COMPLETED" {
            return Ok(None);
        }
        Ok(node["url"].as_str().map(str::to_owned))
    }
}

fn throttle_wait(extensions: &Value) -> Option<Duration> {
    let cost = extensions.get("cost")?;
    let requested = cost.get("requestedQueryCost")?.as_f64()?;
    let status = cost.get("throttleStatus")?;
    let available = status.get("currentlyAvailable")?.as_f64()?;
    let rate = status.get("restoreRate")?.as_f64()?;
    if rate <= 0.0 {
        return None;
    }
    Some(Duration::from_secs_f64(((requested - available).max(0.0) / rate).clamp(0.1, 30.0)))
}

/// A GraphQL request being built.
#[derive(Debug)]
pub struct GraphqlRequest<'a> {
    client: &'a AdminClient,
    query: String,
    variables: Value,
    estimated_cost: f64,
}

impl GraphqlRequest<'_> {
    /// Sets the variables.
    pub fn variables(mut self, variables: Value) -> Self {
        self.variables = variables;
        self
    }

    /// The cost to wait for before sending, when the bucket is known to be low. Defaults to 50.
    pub fn estimated_cost(mut self, cost: f64) -> Self {
        self.estimated_cost = cost.max(1.0);
        self
    }

    /// Sends the request.
    pub async fn send(self) -> Result<GraphqlResponse, GraphqlError> {
        let mut body = json!({ "query": self.query });
        if !self.variables.is_null() {
            body["variables"] = self.variables;
        }
        self.client.send(&body, self.estimated_cost).await
    }
}
