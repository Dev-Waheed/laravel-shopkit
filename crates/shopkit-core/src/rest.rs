//! The REST Admin API, for existing apps and endpoints you have not moved to GraphQL yet.
//!
//! Shopify treats the REST Admin API as legacy: new public apps must use GraphQL. Use
//! [`AdminClient::graphql`] for new code. This client exists so apps moving from
//! laravel-shopify or other REST-based code can port step by step.
//!
//! Sources:
//! - <https://shopify.dev/docs/api/admin-rest> (endpoints, `X-Shopify-Access-Token`)
//! - <https://shopify.dev/docs/api/usage/limits> (`X-Shopify-Shop-Api-Call-Limit`, `Retry-After`)
//! - <https://shopify.dev/docs/api/usage/pagination-rest> (`Link` header, `page_info`)
//!
//! Every call refreshes the token once on `401`, waits and retries on `429` and on
//! `500`/`502`/`503`/`504` (twice), and slows down when the call-limit bucket is nearly full.
//! A `GET` that could not reach Shopify at all is retried twice; other methods are not.
//! `X-Shopify-API-Deprecated-Reason` is logged once per API version and reason.

use std::time::Duration;

use reqwest::Method;
use serde_json::{Value, json};

use crate::graphql::AdminClient;
use crate::manager::TokenError;

/// Why a REST call failed. Messages never include tokens.
#[derive(Debug, thiserror::Error)]
pub enum RestError {
    /// No usable token.
    #[error(transparent)]
    Token(#[from] TokenError),
    /// The path is not a plain Admin API path.
    #[error("`{0}` is not a valid Admin API path")]
    InvalidPath(String),
    /// The request did not complete.
    #[error("could not reach the Admin API: {0}")]
    Transport(String),
    /// Shopify answered with an error status. `message` flattens field errors, such as
    /// `title: can't be blank`.
    #[error("the Admin API answered {status}: {message}")]
    Api {
        /// HTTP status.
        status: u16,
        /// Shopify's error message.
        message: String,
    },
    /// The response body was not JSON.
    #[error("the Admin API returned an unexpected response")]
    BadResponse,
}

impl RestError {
    /// The HTTP status, when Shopify answered.
    pub fn status(&self) -> Option<u16> {
        match self {
            Self::Api { status, .. } => Some(*status),
            _ => None,
        }
    }
}

/// A REST response.
#[derive(Debug, Clone)]
pub struct RestResponse {
    /// HTTP status.
    pub status: u16,
    /// The JSON body (`null` for empty bodies).
    pub body: Value,
    /// The `page_info` of the next page, when there is one.
    pub next_page_info: Option<String>,
    /// The `page_info` of the previous page, when there is one.
    pub previous_page_info: Option<String>,
}

/// Turns `products`, `/products.json` or `/admin/api/2024-01/products.json` into
/// `/admin/api/<version>/products.json`.
fn normalize_path(path: &str, version: &str) -> Result<String, RestError> {
    let invalid = || RestError::InvalidPath(path.chars().take(100).collect());
    if path.trim().starts_with("//") {
        return Err(invalid());
    }
    let mut trimmed = path.trim().trim_start_matches('/');
    if let Some(rest) = trimmed.strip_prefix("admin/api/") {
        trimmed = rest.split_once('/').map(|(_, rest)| rest).ok_or_else(invalid)?;
    } else if let Some(rest) = trimmed.strip_prefix("admin/") {
        trimmed = rest;
    }
    let trimmed = trimmed.strip_suffix(".json").unwrap_or(trimmed);
    let ok = !trimmed.is_empty()
        && !trimmed.contains("..")
        && !trimmed.contains("//")
        && trimmed.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'_' | b'-' | b'.'));
    if !ok {
        return Err(invalid());
    }
    Ok(format!("/admin/api/{version}/{trimmed}.json"))
}

/// Flattens Shopify's REST error bodies into one line.
fn error_message(body: &Value) -> String {
    match body.get("errors").or_else(|| body.get("error")) {
        Some(Value::String(message)) => message.clone(),
        Some(Value::Object(fields)) => {
            let mut parts: Vec<String> = fields
                .iter()
                .map(|(field, messages)| match messages {
                    Value::Array(list) => {
                        let joined = list.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", ");
                        format!("{field}: {joined}")
                    }
                    Value::String(message) => format!("{field}: {message}"),
                    other => format!("{field}: {other}"),
                })
                .collect();
            parts.sort();
            parts.join("; ")
        }
        Some(Value::Array(list)) => {
            list.iter().map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_owned)).collect::<Vec<_>>().join("; ")
        }
        _ => "request failed".to_owned(),
    }
}

/// Reads `page_info` values from a `Link` header.
fn page_infos(link: Option<&str>) -> (Option<String>, Option<String>) {
    let mut next = None;
    let mut previous = None;
    for part in link.unwrap_or_default().split(',') {
        let Some((url_part, rel_part)) = part.split_once(';') else { continue };
        let url = url_part.trim().trim_start_matches('<').trim_end_matches('>');
        let Ok(parsed) = url::Url::parse(url) else { continue };
        let Some(info) = parsed.query_pairs().find(|(k, _)| k == "page_info").map(|(_, v)| v.into_owned()) else {
            continue;
        };
        if rel_part.contains("rel=\"next\"") {
            next = Some(info);
        } else if rel_part.contains("rel=\"previous\"") {
            previous = Some(info);
        }
    }
    (next, previous)
}

/// Flattens a JSON object of filters into query pairs.
fn query_pairs(query: &Value) -> Vec<(String, String)> {
    match query {
        Value::Object(map) => map
            .iter()
            .filter(|(_, v)| !v.is_null())
            .map(|(k, v)| (k.clone(), v.as_str().map_or_else(|| v.to_string(), str::to_owned)))
            .collect(),
        _ => Vec::new(),
    }
}

/// REST access for one shop. Get it with [`AdminClient::rest`].
#[derive(Debug, Clone, Copy)]
pub struct Rest<'a> {
    client: &'a AdminClient,
}

impl AdminClient {
    /// The REST Admin API for this shop. Legacy; prefer [`AdminClient::graphql`].
    pub fn rest(&self) -> Rest<'_> {
        Rest { client: self }
    }
}

impl<'a> Rest<'a> {
    /// Sends any REST request. `path` may be `products`, `/products.json` or a full
    /// `/admin/api/<version>/...` path; the configured version is always used.
    pub async fn request(
        &self,
        method: Method,
        path: &str,
        query: &Value,
        body: Option<&Value>,
    ) -> Result<RestResponse, RestError> {
        let manager = self.client.manager();
        let config = manager.config();
        let shop = self.client.shop();
        let mut url = config.shop_base(shop);
        url.set_path(&normalize_path(path, &config.api_version)?);
        {
            let pairs = query_pairs(query);
            if !pairs.is_empty() {
                url.query_pairs_mut().extend_pairs(pairs);
            }
        }

        let mut token = manager.fresh_offline(shop).await?;
        let (mut refreshed, mut throttled, mut server_errors, mut unreachable) = (false, 0u32, 0u32, 0u64);
        loop {
            let mut request = self
                .client
                .http()
                .request(method.clone(), url.clone())
                .header("X-Shopify-Access-Token", token.access_token.expose())
                .header("accept", "application/json");
            if let Some(body) = body {
                request = request.json(body);
            }
            if config.shop_base_override.is_some() {
                request = request.header("x-shopkit-shop", shop.as_str());
            }
            let response = match request.send().await {
                Ok(response) => response,
                // A GET that never reached Shopify (connect error) is safe to repeat.
                Err(e) if method == Method::GET && e.is_connect() && unreachable < 2 => {
                    unreachable += 1;
                    tokio::time::sleep(Duration::from_millis(200 * unreachable)).await;
                    continue;
                }
                Err(e) => return Err(RestError::Transport(e.without_url().to_string())),
            };
            let status = response.status().as_u16();
            let headers = response.headers().clone();
            crate::graphql::warn_if_deprecated(&headers, &config.api_version);

            match status {
                401 if !refreshed => {
                    refreshed = true;
                    token = manager.refresh(shop, Some(token.version)).await?;
                    continue;
                }
                429 if throttled < 3 => {
                    throttled += 1;
                    let wait = headers
                        .get("retry-after")
                        .and_then(|v| v.to_str().ok())
                        .and_then(|v| v.parse::<f64>().ok())
                        .unwrap_or(1.0);
                    tokio::time::sleep(Duration::from_secs_f64(wait.clamp(0.1, 30.0))).await;
                    continue;
                }
                500 | 502 | 503 | 504 if server_errors < 2 => {
                    server_errors += 1;
                    tokio::time::sleep(Duration::from_millis(500 * u64::from(server_errors))).await;
                    continue;
                }
                _ => {}
            }

            // Slow down when the leaky bucket is nearly full ("used/limit").
            if let Some((used, limit)) = headers
                .get("x-shopify-shop-api-call-limit")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.split_once('/'))
                .and_then(|(u, l)| Some((u.trim().parse::<u32>().ok()?, l.trim().parse::<u32>().ok()?)))
                && used + 2 >= limit
            {
                tokio::time::sleep(Duration::from_millis(500)).await;
            }

            let bytes = response.bytes().await.map_err(|e| RestError::Transport(e.without_url().to_string()))?;
            let body: Value = if bytes.is_empty() {
                Value::Null
            } else {
                serde_json::from_slice(&bytes).map_err(|_| RestError::BadResponse)?
            };
            if !(200..300).contains(&status) {
                return Err(RestError::Api { status, message: error_message(&body) });
            }
            let (next_page_info, previous_page_info) = page_infos(headers.get("link").and_then(|v| v.to_str().ok()));
            return Ok(RestResponse { status, body, next_page_info, previous_page_info });
        }
    }

    /// `GET`, with query parameters from a JSON object.
    pub async fn get(&self, path: &str, query: Value) -> Result<RestResponse, RestError> {
        self.request(Method::GET, path, &query, None).await
    }

    /// `POST` a JSON body.
    pub async fn post(&self, path: &str, body: Value) -> Result<RestResponse, RestError> {
        self.request(Method::POST, path, &Value::Null, Some(&body)).await
    }

    /// `PUT` a JSON body.
    pub async fn put(&self, path: &str, body: Value) -> Result<RestResponse, RestError> {
        self.request(Method::PUT, path, &Value::Null, Some(&body)).await
    }

    /// `DELETE`.
    pub async fn delete(&self, path: &str) -> Result<RestResponse, RestError> {
        self.request(Method::DELETE, path, &Value::Null, None).await
    }

    /// The shop's details (`GET /shop.json`), returned as the `shop` object.
    pub async fn shop(&self) -> Result<Value, RestError> {
        Ok(self.get("shop", Value::Null).await?.body["shop"].clone())
    }

    /// Products.
    pub fn products(&self) -> Resource<'a> {
        Resource { rest: *self, plural: "products", singular: "product" }
    }

    /// Orders.
    pub fn orders(&self) -> Resource<'a> {
        Resource { rest: *self, plural: "orders", singular: "order" }
    }

    /// Customers.
    pub fn customers(&self) -> Resource<'a> {
        Resource { rest: *self, plural: "customers", singular: "customer" }
    }

    /// Webhook subscriptions.
    pub fn webhooks(&self) -> Resource<'a> {
        Resource { rest: *self, plural: "webhooks", singular: "webhook" }
    }

    /// Script tags (legacy; theme app extensions replace them on Online Store 2.0).
    pub fn script_tags(&self) -> Resource<'a> {
        Resource { rest: *self, plural: "script_tags", singular: "script_tag" }
    }

    /// Any other resource, such as `("custom_collections", "custom_collection")`.
    pub fn resource(&self, plural: &'static str, singular: &'static str) -> Resource<'a> {
        Resource { rest: *self, plural, singular }
    }
}

/// A page of records.
#[derive(Debug, Clone)]
pub struct Page {
    /// The records.
    pub items: Vec<Value>,
    /// Pass to [`Resource::list_page`] for the next page.
    pub next_page_info: Option<String>,
    /// Pass to [`Resource::list_page`] for the previous page.
    pub previous_page_info: Option<String>,
}

/// CRUD helpers for one REST resource.
#[derive(Debug, Clone, Copy)]
pub struct Resource<'a> {
    rest: Rest<'a>,
    plural: &'static str,
    singular: &'static str,
}

impl Resource<'_> {
    fn page(&self, response: RestResponse) -> Page {
        let items = response.body[self.plural].as_array().cloned().unwrap_or_default();
        Page { items, next_page_info: response.next_page_info, previous_page_info: response.previous_page_info }
    }

    /// The first page, up to `limit` (max 250), with filters such as `{"vendor": "Acme"}`.
    pub async fn list(&self, limit: u32, filters: Value) -> Result<Page, RestError> {
        let mut query = if filters.is_object() { filters } else { json!({}) };
        query["limit"] = json!(limit.clamp(1, 250));
        Ok(self.page(self.rest.get(self.plural, query).await?))
    }

    /// Another page, from a `page_info` cursor.
    pub async fn list_page(&self, limit: u32, page_info: &str) -> Result<Page, RestError> {
        let query = json!({ "limit": limit.clamp(1, 250), "page_info": page_info });
        Ok(self.page(self.rest.get(self.plural, query).await?))
    }

    /// One record by ID.
    pub async fn get(&self, id: u64) -> Result<Value, RestError> {
        let response = self.rest.get(&format!("{}/{id}", self.plural), Value::Null).await?;
        Ok(response.body[self.singular].clone())
    }

    /// Creates a record from its fields (without the wrapping key).
    pub async fn create(&self, fields: Value) -> Result<Value, RestError> {
        let response = self.rest.post(self.plural, json!({ self.singular: fields })).await?;
        Ok(response.body[self.singular].clone())
    }

    /// Updates a record.
    pub async fn update(&self, id: u64, fields: Value) -> Result<Value, RestError> {
        let response = self.rest.put(&format!("{}/{id}", self.plural), json!({ self.singular: fields })).await?;
        Ok(response.body[self.singular].clone())
    }

    /// Deletes a record.
    pub async fn delete(&self, id: u64) -> Result<(), RestError> {
        self.rest.delete(&format!("{}/{id}", self.plural)).await?;
        Ok(())
    }

    /// The number of records matching the filters.
    pub async fn count(&self, filters: Value) -> Result<u64, RestError> {
        let response = self.rest.get(&format!("{}/count", self.plural), filters).await?;
        response.body["count"].as_u64().ok_or(RestError::BadResponse)
    }

    /// Customer search (`customers/search.json?query=`). Only meaningful for customers.
    pub async fn search(&self, query: &str, limit: u32) -> Result<Vec<Value>, RestError> {
        let response = self
            .rest
            .get(&format!("{}/search", self.plural), json!({ "query": query, "limit": limit.clamp(1, 250) }))
            .await?;
        Ok(response.body[self.plural].as_array().cloned().unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn paths_are_normalized() {
        for (input, expected) in [
            ("products", "/admin/api/2026-10/products.json"),
            ("/products.json", "/admin/api/2026-10/products.json"),
            ("/admin/api/2024-01/products/1.json", "/admin/api/2026-10/products/1.json"),
            ("admin/orders/count", "/admin/api/2026-10/orders/count.json"),
        ] {
            assert_eq!(normalize_path(input, "2026-10").unwrap(), expected, "{input}");
        }
        for bad in ["", "../secrets", "products?x=1", "//evil.com/x", "products#x", "prod ucts"] {
            assert!(normalize_path(bad, "2026-10").is_err(), "{bad}");
        }
    }

    #[test]
    fn errors_are_flattened() {
        assert_eq!(error_message(&json!({ "errors": { "title": ["can't be blank"] } })), "title: can't be blank");
        assert_eq!(error_message(&json!({ "errors": "Not Found" })), "Not Found");
        assert_eq!(
            error_message(&json!({ "errors": { "title": ["is too long"], "handle": "taken" } })),
            "handle: taken; title: is too long"
        );
    }

    #[test]
    fn link_headers_are_parsed() {
        let link = r#"<https://a.myshopify.com/admin/api/2026-10/products.json?limit=2&page_info=abc>; rel="previous", <https://a.myshopify.com/admin/api/2026-10/products.json?limit=2&page_info=def>; rel="next""#;
        assert_eq!(page_infos(Some(link)), (Some("def".into()), Some("abc".into())));
        assert_eq!(page_infos(None), (None, None));
    }
}
