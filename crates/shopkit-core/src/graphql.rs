//! A small GraphQL Admin API client that respects Shopify's cost-based rate limits.
//!
//! Sources:
//! - <https://shopify.dev/docs/api/admin-graphql> (endpoint and `X-Shopify-Access-Token`)
//! - <https://shopify.dev/docs/api/usage/limits> (`extensions.cost.throttleStatus`, leaky bucket)
//! - <https://shopify.dev/docs/api/usage/pagination-graphql> (`pageInfo { hasNextPage endCursor }`)
//! - <https://shopify.dev/docs/api/admin-rest/usage/versioning> and
//!   <https://shopify.dev/changelog/graphql-return-actual-deprecation-reasons>
//!   (`X-Shopify-API-Deprecated-Reason`)
//!
//! An `AdminClient` can only be made from a shop whose identity ShopKit has already
//! established (a verified session token, a verified webhook, or a stored install), so
//! request input can never pick which shop's token is used.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde::de::DeserializeOwned;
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
    /// The data did not match the type asked for (see [`GraphqlResponse::data_as`]), or a
    /// bulk result line was not JSON.
    #[error("the Admin API response did not match the expected shape: {0}")]
    Decode(String),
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

    /// The `data` object as your own type.
    pub fn data_as<T: DeserializeOwned>(&self) -> Result<T, GraphqlError> {
        T::deserialize(&self.data).map_err(|e| GraphqlError::Decode(e.to_string()))
    }
}

/// Nodes collected by [`GraphqlRequest::paginate`].
#[derive(Debug, Clone, Default)]
pub struct Paginated {
    /// The nodes of every page fetched, in order.
    pub nodes: Vec<Value>,
    /// The cursor to resume from (as the `after` variable) when the page limit stopped
    /// the walk before the last page; `None` when every page was read.
    pub next_cursor: Option<String>,
}

/// Process-wide record of the deprecation reasons already logged, so each one is logged
/// once. Bounded so a stream of distinct reasons cannot grow it without limit.
fn first_deprecation(version: &str, reason: &str) -> bool {
    static SEEN: OnceLock<Mutex<HashSet<(String, String)>>> = OnceLock::new();
    let mut seen = SEEN.get_or_init(Mutex::default).lock().unwrap_or_else(|p| p.into_inner());
    seen.len() < 256 && seen.insert((version.to_owned(), reason.to_owned()))
}

/// Logs `X-Shopify-API-Deprecated-Reason` once per API version and reason.
pub(crate) fn warn_if_deprecated(headers: &reqwest::header::HeaderMap, configured_version: &str) {
    let Some(reason) = headers.get("x-shopify-api-deprecated-reason").and_then(|v| v.to_str().ok()) else {
        return;
    };
    let reason: String = reason.chars().take(500).collect();
    let version =
        headers.get("x-shopify-api-version").and_then(|v| v.to_str().ok()).unwrap_or(configured_version).to_owned();
    if first_deprecation(&version, &reason) {
        tracing::warn!(api_version = %version, %reason, "Shopify reports a deprecated Admin API call");
    }
}

/// Whether a GraphQL document defines a mutation (outside strings and comments, at the
/// top level).
fn is_mutation(document: &str) -> bool {
    let bytes = document.as_bytes();
    let (mut i, mut depth) = (0, 0i32);
    while i < bytes.len() {
        match bytes[i] {
            b'#' => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'"' if document[i..].starts_with("\"\"\"") => {
                i = document[i + 3..].find("\"\"\"").map_or(bytes.len(), |end| i + 3 + end + 2);
            }
            b'"' => {
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' {
                    i += if bytes[i] == b'\\' { 2 } else { 1 };
                }
            }
            b'{' => depth += 1,
            b'}' => depth -= 1,
            b if b.is_ascii_alphabetic() || b == b'_' || b == b'$' || b == b'@' => {
                let start = i;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'_' | b'$' | b'@')) {
                    i += 1;
                }
                if depth == 0 && &document[start..i] == "mutation" {
                    return true;
                }
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    false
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
        GraphqlRequest {
            client: self,
            query: query.into(),
            variables: Value::Null,
            estimated_cost: 50.0,
            retry_transport: None,
        }
    }

    async fn send(
        &self,
        body: &Value,
        estimated_cost: f64,
        retry_transport: bool,
    ) -> Result<GraphqlResponse, GraphqlError> {
        let config = self.manager.config();
        let mut url = config.shop_base(&self.shop);
        url.set_path(&format!("/admin/api/{}/graphql.json", config.api_version));

        let mut token = self.manager.fresh_offline(&self.shop).await?;
        let mut refreshed = false;
        let mut throttled_attempts = 0;
        let mut server_attempts = 0;
        let mut transport_attempts = 0u64;

        loop {
            if let Some(wait) = self.throttle.wait_before(&self.shop, estimated_cost) {
                tokio::time::sleep(wait).await;
            }
            let mut request =
                self.http.post(url.clone()).header("X-Shopify-Access-Token", token.access_token.expose()).json(body);
            if config.shop_base_override.is_some() {
                request = request.header("x-shopkit-shop", self.shop.as_str());
            }
            let response = match request.send().await {
                Ok(response) => response,
                // A connect error means the request never reached Shopify.
                Err(e) if retry_transport && e.is_connect() && transport_attempts < 2 => {
                    transport_attempts += 1;
                    tokio::time::sleep(Duration::from_millis(200 * transport_attempts)).await;
                    continue;
                }
                Err(e) => return Err(GraphqlError::Transport(e.without_url().to_string())),
            };
            let status = response.status().as_u16();
            warn_if_deprecated(response.headers(), &config.api_version);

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
    retry_transport: Option<bool>,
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

    /// Whether to retry (twice, after a short pause) when Shopify could not be reached at
    /// all. On by default for queries; off for mutations, which you should only retry
    /// when running them twice is harmless.
    pub fn retry_transport_errors(mut self, retry: bool) -> Self {
        self.retry_transport = Some(retry);
        self
    }

    /// Sends the request.
    pub async fn send(self) -> Result<GraphqlResponse, GraphqlError> {
        let retry = self.retry_transport.unwrap_or_else(|| !is_mutation(&self.query));
        let mut body = json!({ "query": self.query });
        if !self.variables.is_null() {
            body["variables"] = self.variables;
        }
        self.client.send(&body, self.estimated_cost, retry).await
    }

    /// Sends the request and deserializes `data` into `T`.
    pub async fn send_as<T: DeserializeOwned>(self) -> Result<T, GraphqlError> {
        self.send().await?.data_as()
    }

    /// Follows cursor pagination and collects every node of one connection.
    ///
    /// `connection` is the dot-separated path to the connection inside `data`, such as
    /// `products` or `shop.metafields`. The query must take an `$after: String` variable
    /// and select `pageInfo { hasNextPage endCursor }` and `nodes` (or `edges { node }`)
    /// on the connection. An `after` you set in [`GraphqlRequest::variables`] is the
    /// starting cursor. At most `max_pages` requests are made; when more pages remain,
    /// [`Paginated::next_cursor`] says where to resume. A path that does not lead to an
    /// object is [`GraphqlError::BadResponse`].
    pub async fn paginate(self, connection: &str, max_pages: u32) -> Result<Paginated, GraphqlError> {
        let retry = self.retry_transport.unwrap_or_else(|| !is_mutation(&self.query));
        let mut variables = if self.variables.is_object() { self.variables } else { json!({}) };
        let mut out = Paginated::default();
        for _ in 0..max_pages.max(1) {
            if variables.get("after").is_none() {
                variables["after"] = Value::Null;
            }
            let body = json!({ "query": self.query, "variables": variables });
            let response = self.client.send(&body, self.estimated_cost, retry).await?;
            let page = connection.split('.').try_fold(&response.data, |value, key| value.get(key));
            let Some(page) = page.filter(|p| p.is_object()) else {
                return Err(GraphqlError::BadResponse);
            };
            match page.get("nodes").and_then(Value::as_array) {
                Some(nodes) => out.nodes.extend(nodes.iter().cloned()),
                None => out.nodes.extend(
                    page["edges"].as_array().into_iter().flatten().filter_map(|edge| edge.get("node")).cloned(),
                ),
            }
            let cursor = page["pageInfo"]["endCursor"].as_str();
            if page["pageInfo"]["hasNextPage"].as_bool() != Some(true) || cursor.is_none() {
                out.next_cursor = None;
                return Ok(out);
            }
            out.next_cursor = cursor.map(str::to_owned);
            variables["after"] = json!(cursor);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mutations_are_recognised() {
        for doc in [
            "mutation { a }",
            "  mutation Save($id: ID!) { a(id: $id) { b } }",
            "# query\nmutation M { a }",
            "fragment F on Product { id } mutation M { a { ...F } }",
        ] {
            assert!(is_mutation(doc), "{doc}");
        }
        for doc in [
            "{ shop { name } }",
            "query Q { shop { mutation: name } }",
            "query Q($mutation: String) { a(x: \"mutation\") }",
            "query Q { a(x: \"\"\"\nmutation\n\"\"\") }",
            "# mutation\nquery Q { a }",
        ] {
            assert!(!is_mutation(doc), "{doc}");
        }
    }

    #[test]
    fn each_deprecation_is_logged_once() {
        assert!(first_deprecation("2026-10", "unit-test reason"));
        assert!(!first_deprecation("2026-10", "unit-test reason"));
        assert!(first_deprecation("2026-07", "unit-test reason"));
    }
}
