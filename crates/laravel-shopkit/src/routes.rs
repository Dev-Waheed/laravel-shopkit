//! ShopKit's routes: the webhook endpoint and the session-token bounce page.

use laravel::axum::body::Bytes;
use laravel::axum::extract::RawQuery;
use laravel::axum::http::{HeaderMap, HeaderValue, StatusCode};
use laravel::axum::response::{IntoResponse, Response};
use laravel::container::Inject;
use laravel::http::{Next, Request, middleware};
use shopkit_core::shop::ShopDomain;
use shopkit_core::webhooks::{Receipt, VerifiedWebhook, WebhookError, WebhookHeaders, topics, verify_delivery};

use crate::extract::bounce_page;
use crate::jobs::ProcessWebhook;
use crate::service::ShopKit;
use crate::store::{installed_at, mark_receipt, set_shop_status, update_scopes, upsert_charge};

/// Path of the bounce page, inside the `web` group.
pub fn bounce_path(prefix: &str) -> String {
    format!("/{}/session-token", prefix.trim_matches('/'))
}

/// Path of the webhook endpoint, inside the `api` group (so the full path is
/// `/api/<prefix>/webhooks`).
pub fn webhook_path(prefix: &str) -> String {
    format!("/{}/webhooks", prefix.trim_matches('/'))
}

/// `GET /<prefix>/session-token`: the bounce page.
pub async fn session_token_bounce(shopkit: Inject<ShopKit>, RawQuery(query): RawQuery) -> Response {
    let base = shopkit.app_config().app_url.as_str().trim_end_matches('/').to_owned();
    let reload = query
        .as_deref()
        .map(|q| url::form_urlencoded::parse(q.as_bytes()).into_owned().collect::<Vec<_>>())
        .unwrap_or_default()
        .into_iter()
        .find(|(k, _)| k == "shopify-reload")
        .map(|(_, v)| v);
    // Only reload URLs on this app's own origin.
    let same_origin = reload.as_deref().is_some_and(|r| r == base || r.starts_with(&format!("{base}/")));
    if !same_origin {
        return (StatusCode::BAD_REQUEST, "Invalid reload target").into_response();
    }
    let shop = query
        .as_deref()
        .and_then(|q| url::form_urlencoded::parse(q.as_bytes()).find(|(k, _)| k == "shop").map(|(_, v)| v.into_owned()))
        .and_then(|s| ShopDomain::parse(&s).ok());
    let api_key = match &shop {
        Some(shop) => shopkit.app_config().client_id_for(shop),
        None => shopkit.app_config().client_id.as_str(),
    };
    bounce_page(api_key)
}

/// `POST /api/<prefix>/webhooks`: every webhook topic arrives here.
///
/// Verifies the HMAC over the raw body, ignores repeated deliveries by webhook ID,
/// applies ShopKit's own effects (forget tokens on `app/uninstalled`, mark the shop
/// redacted on `shop/redact`), then queues your handlers and answers right away.
pub async fn receive_webhook(shopkit: Inject<ShopKit>, headers: HeaderMap, body: Bytes) -> Response {
    let read = WebhookHeaders::read(|name| headers.get(name).and_then(|v| v.to_str().ok()).map(str::to_owned));
    let webhook = match verify_delivery(shopkit.app_config(), &read, &body) {
        Ok(webhook) => webhook,
        Err(WebhookError::Signature(_)) => return StatusCode::UNAUTHORIZED.into_response(),
        Err(error) => {
            tracing::warn!(%error, "rejected a webhook");
            return StatusCode::BAD_REQUEST.into_response();
        }
    };

    match shopkit.receipts.record(&webhook).await {
        Ok(Receipt::Duplicate) => return StatusCode::OK.into_response(),
        Ok(Receipt::New) => {}
        Err(error) => {
            tracing::error!(%error, "could not record a webhook receipt");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    }

    let run_handlers = match builtin_effects(&shopkit, &webhook).await {
        Ok(run_handlers) => run_handlers,
        Err(error) => {
            tracing::error!(%error, topic = %webhook.topic, shop = %webhook.shop, "webhook handling failed");
            return failed(&webhook).await;
        }
    };

    if run_handlers && shopkit.hooks.has_webhook_handler(&webhook.topic) {
        let job = ProcessWebhook {
            topic: webhook.topic.clone(),
            shop: webhook.shop.as_str().to_owned(),
            webhook_id: webhook.webhook_id.clone(),
            event_id: webhook.event_id.clone(),
            payload: webhook.payload.clone(),
        };
        if let Err(error) = job.dispatch().await {
            tracing::error!(%error, topic = %webhook.topic, "could not queue the webhook");
            return failed(&webhook).await;
        }
    } else {
        if is_customer_privacy_topic(&webhook.topic) {
            tracing::warn!(
                topic = %webhook.topic,
                shop = %webhook.shop,
                "no on_webhook handler for a mandatory privacy topic; answered 200 but nothing was done"
            );
        }
        if let Err(error) = mark_receipt(&webhook.webhook_id, "processed").await {
            tracing::warn!(%error, "could not mark a webhook receipt");
        }
    }
    StatusCode::OK.into_response()
}

/// `customers/data_request` and `customers/redact` need the app's own handler: ShopKit
/// keeps no customer data, so it cannot answer them itself.
pub(crate) fn is_customer_privacy_topic(topic: &str) -> bool {
    let topic = topic.to_ascii_lowercase();
    topic == topics::CUSTOMERS_DATA_REQUEST || topic == topics::CUSTOMERS_REDACT
}

/// Answers `500` so Shopify retries, and lets the retry through the duplicate check.
async fn failed(webhook: &VerifiedWebhook) -> Response {
    if let Err(error) = mark_receipt(&webhook.webhook_id, "failed").await {
        tracing::warn!(%error, "could not mark a webhook receipt");
    }
    StatusCode::INTERNAL_SERVER_ERROR.into_response()
}

/// ShopKit's own handling of a delivery. Returns whether the app's handlers should run.
async fn builtin_effects(shopkit: &ShopKit, webhook: &VerifiedWebhook) -> laravel::Result<bool> {
    let shop = &webhook.shop;
    match webhook.topic.as_str() {
        topics::APP_UNINSTALLED => {
            // A late delivery from before the latest install (Shopify retried it, or
            // the merchant reinstalled quickly) must not delete the new tokens.
            if let Some(triggered) =
                webhook.triggered_at.as_deref().and_then(shopkit_core::webhooks::parse_triggered_at)
                && let Some(installed) = installed_at(shop).await?
                && triggered < installed
            {
                tracing::info!(%shop, "ignored an app/uninstalled from before the latest install");
                return Ok(false);
            }
            shopkit.manager.forget(shop).await.map_err(|e| laravel::abort_with(500, e.to_string()))?;
            // Shopify may deliver the same uninstall more than once, with different
            // webhook IDs and at the same moment. Only the delivery that changes the
            // status runs the app's uninstall handlers.
            let changed = set_shop_status(shop, "uninstalled").await?;
            if !changed {
                tracing::info!(%shop, "app/uninstalled already handled");
            }
            Ok(changed)
        }
        topics::SHOP_REDACT => {
            shopkit.manager.forget(shop).await.map_err(|e| laravel::abort_with(500, e.to_string()))?;
            set_shop_status(shop, "redacted").await?;
            Ok(true)
        }
        topics::APP_SUBSCRIPTIONS_UPDATE => {
            let sub = &webhook.payload["app_subscription"];
            let (Some(id), Some(name), Some(status)) =
                (sub["admin_graphql_api_id"].as_str(), sub["name"].as_str(), sub["status"].as_str())
            else {
                return Ok(true);
            };
            let test = sub["test"].as_bool().unwrap_or(false);
            let status = status.to_ascii_uppercase();
            upsert_charge(shop, id, "recurring", name, &status, test).await?;
            shopkit
                .hooks
                .run_plan_changed(crate::service::PlanEvent {
                    shop: shop.clone(),
                    charge_id: id.to_owned(),
                    plan: name.to_owned(),
                    status,
                })
                .await;
            Ok(true)
        }
        topics::APP_SCOPES_UPDATE => {
            let Some(current) = webhook.payload["current"].as_array() else { return Ok(true) };
            let scopes: Vec<&str> = current.iter().filter_map(|s| s.as_str()).collect();
            update_scopes(shop, &scopes.join(",")).await?;
            Ok(true)
        }
        _ => Ok(true),
    }
}

/// Adds `Content-Security-Policy: frame-ancestors` so the Shopify admin may embed the
/// app's pages. Registered on the `web` group by the service provider.
///
/// The `shop` parameter only widens which admin may frame the page; it grants no access.
#[middleware]
pub async fn allow_admin_framing(request: Request, next: Next) -> laravel::Result<laravel::http::Response> {
    let shop = request
        .uri()
        .query()
        .and_then(|q| url::form_urlencoded::parse(q.as_bytes()).find(|(k, _)| k == "shop").map(|(_, v)| v.into_owned()))
        .and_then(|s| ShopDomain::parse(&s).ok());
    let policy = match shop {
        Some(shop) => format!("frame-ancestors https://{} https://admin.shopify.com;", shop.as_str()),
        None => "frame-ancestors https://admin.shopify.com;".to_owned(),
    };
    let response = next.run(request).await;
    Ok(response.with_header(
        "content-security-policy",
        HeaderValue::from_str(&policy)
            .unwrap_or(HeaderValue::from_static("frame-ancestors https://admin.shopify.com;")),
    ))
}

/// Answers CORS for UI extensions (admin, checkout, customer account, POS), which run on
/// Shopify's extension domain and call your `/api/*` routes with a session token.
/// Registered as global middleware when `SHOPKIT_EXTENSION_CORS` is on (the default).
#[middleware]
pub async fn extension_cors(request: Request, next: Next) -> laravel::Result<laravel::http::Response> {
    let settings = laravel::config().section::<crate::config::ShopKitConfig>().clone();
    let origin = request.header("origin").map(str::to_owned);
    let allowed = settings.extension_cors
        && request.path().starts_with("/api/")
        && origin.as_deref().is_some_and(|o| settings.allowed_origins().iter().any(|a| a == o));
    if !allowed {
        return Ok(next.run(request).await);
    }
    let origin = origin.unwrap_or_default();
    let origin_value = HeaderValue::from_str(&origin).unwrap_or(HeaderValue::from_static("null"));
    if request.method() == laravel::axum::http::Method::OPTIONS {
        let mut response = StatusCode::NO_CONTENT.into_response();
        let headers = response.headers_mut();
        headers.insert("access-control-allow-origin", origin_value);
        headers
            .insert("access-control-allow-methods", HeaderValue::from_static("GET, POST, PUT, PATCH, DELETE, OPTIONS"));
        headers.insert(
            "access-control-allow-headers",
            HeaderValue::from_static("Authorization, Content-Type, Accept, X-Requested-With"),
        );
        headers.insert("access-control-max-age", HeaderValue::from_static("7200"));
        headers.insert("vary", HeaderValue::from_static("Origin"));
        return Ok(laravel::http::Response::new(response));
    }
    let response = next.run(request).await;
    Ok(response
        .with_header("access-control-allow-origin", origin_value)
        .with_header("vary", HeaderValue::from_static("Origin")))
}
