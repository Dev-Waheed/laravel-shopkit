//! Using shopkit-core with plain Axum: session-token auth, token exchange and a webhook
//! endpoint. Run with real credentials:
//!
//! ```shell
//! SHOPIFY_API_KEY=... SHOPIFY_API_SECRET=... SHOPIFY_APP_URL=https://... \
//!   cargo run -p shopkit-core --example axum_app
//! ```

use std::sync::Arc;

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use shopkit_core::clock::{Clock, SystemClock};
use shopkit_core::oauth::TokenClient;
use shopkit_core::tokens::MemoryTokenStore;
use shopkit_core::webhooks::{MemoryReceiptStore, Receipt, ReceiptStore, WebhookHeaders, verify_delivery};
use shopkit_core::{AdminClient, AppConfig, Throttle, TokenManager};

#[derive(Clone)]
struct AppState {
    manager: TokenManager,
    http: reqwest::Client,
    throttle: Throttle,
    receipts: Arc<MemoryReceiptStore>,
}

/// `GET /api/shop`, called by the embedded frontend with `Authorization: Bearer <token>`.
async fn shop(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let Some(token) =
        headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer "))
    else {
        return (StatusCode::UNAUTHORIZED, [("X-Shopify-Retry-Invalid-Session-Request", "1")]).into_response();
    };
    let config = state.manager.config();
    let Ok(claims) = config.verify_session_token(token, SystemClock.now()) else {
        return (StatusCode::UNAUTHORIZED, [("X-Shopify-Retry-Invalid-Session-Request", "1")]).into_response();
    };
    // Token exchange on first use, refresh when needed.
    if let Err(error) = state.manager.ensure_installed(&claims, token).await {
        return (StatusCode::BAD_GATEWAY, error.to_string()).into_response();
    }
    let admin = AdminClient::for_established_shop(
        claims.shop.clone(),
        state.manager.clone(),
        state.http.clone(),
        state.throttle.clone(),
    );
    match admin.graphql("{ shop { name myshopifyDomain } }").send().await {
        Ok(response) => axum::Json(response.data).into_response(),
        Err(error) => (StatusCode::BAD_GATEWAY, error.to_string()).into_response(),
    }
}

/// `POST /webhooks`, for every topic.
async fn webhooks(State(state): State<AppState>, headers: HeaderMap, body: Bytes) -> StatusCode {
    let read = WebhookHeaders::read(|name| headers.get(name).and_then(|v| v.to_str().ok()).map(str::to_owned));
    let Ok(webhook) = verify_delivery(state.manager.config(), &read, &body) else {
        return StatusCode::UNAUTHORIZED;
    };
    if matches!(state.receipts.record(&webhook).await, Ok(Receipt::Duplicate)) {
        return StatusCode::OK;
    }
    if webhook.topic == "app/uninstalled" {
        let _ = state.manager.forget(&webhook.shop).await;
    }
    // Hand the rest to your job queue and answer quickly.
    StatusCode::OK
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let config = AppConfig::new(
        std::env::var("SHOPIFY_API_KEY")?,
        std::env::var("SHOPIFY_API_SECRET")?,
        std::env::var("SHOPIFY_APP_URL")?.parse()?,
    );
    let http = reqwest::Client::new();
    // Use a TokenStore backed by your database in production.
    let manager = TokenManager::new(
        Arc::new(config),
        Arc::new(MemoryTokenStore::new()),
        TokenClient::new(http.clone()),
        Arc::new(SystemClock),
    );
    let state =
        AppState { manager, http, throttle: Throttle::default(), receipts: Arc::new(MemoryReceiptStore::default()) };

    let app = Router::new().route("/api/shop", get(shop)).route("/webhooks", post(webhooks)).with_state(state);
    let listener = tokio::net::TcpListener::bind("0.0.0.0:3000").await?;
    axum::serve(listener, app).await?;
    Ok(())
}
