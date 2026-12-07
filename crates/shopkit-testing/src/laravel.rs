//! Helpers for Laravel Rust app tests (the `laravel` feature).
//!
//! ```ignore
//! use shopkit_testing::laravel::{ShopKitRequest, send_webhook};
//!
//! // Call an API route as a shop: the first request installs it (token exchange).
//! app.get("/api/products").acting_as_shop("cool.myshopify.com").await.assert_ok();
//!
//! // Deliver a signed webhook to ShopKit's endpoint.
//! send_webhook(&app, "orders/create", "cool.myshopify.com", "wh-1", &json!({ "id": 7 })).await.assert_ok();
//! ```
//!
//! Session tokens are minted with the system clock and the test app must use
//! [`CLIENT_ID`](crate::CLIENT_ID) and [`CLIENT_SECRET`](crate::CLIENT_SECRET) as
//! `SHOPIFY_API_KEY` and `SHOPIFY_API_SECRET`.

use laravel::testing::{MakesHttpRequests, TestRequest};
use serde_json::Value;

use crate::{mint_session_token, signed_webhook, signed_webhook_at};

/// ShopKit's webhook endpoint with the default route prefix.
pub const WEBHOOK_PATH: &str = "/api/shopkit/webhooks";

fn unix_now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// A session token for `shop` (staff user `1`), valid for a minute.
pub fn session_token(shop: &str) -> String {
    mint_session_token(shop, "1", unix_now(), 60)
}

/// The `Authorization: Bearer <session token>` header for `shop`, as App Bridge sends it.
pub fn authorization(shop: &str) -> (&'static str, String) {
    ("Authorization", format!("Bearer {}", session_token(shop)))
}

/// Shopify-flavoured additions to Laravel Rust's [`TestRequest`].
pub trait ShopKitRequest: Sized {
    /// Sends the request with a fresh session token for `shop`, as the embedded app's
    /// frontend would. The first such request installs the shop.
    fn acting_as_shop(self, shop: &str) -> Self;

    /// Makes the request a signed webhook delivery: Shopify's headers and the JSON body.
    fn webhook(self, topic: &str, shop: &str, webhook_id: &str, body: &Value) -> Self;

    /// [`webhook`](Self::webhook) with `X-Shopify-Triggered-At` at `triggered_at` (unix
    /// seconds), for late or out-of-order deliveries.
    fn webhook_at(self, topic: &str, shop: &str, webhook_id: &str, body: &Value, triggered_at: i64) -> Self;
}

impl ShopKitRequest for TestRequest {
    fn acting_as_shop(self, shop: &str) -> Self {
        self.token(session_token(shop))
    }

    fn webhook(self, topic: &str, shop: &str, webhook_id: &str, body: &Value) -> Self {
        with_delivery(self, signed_webhook(topic, shop, webhook_id, body))
    }

    fn webhook_at(self, topic: &str, shop: &str, webhook_id: &str, body: &Value, triggered_at: i64) -> Self {
        with_delivery(self, signed_webhook_at(topic, shop, webhook_id, body, triggered_at))
    }
}

fn with_delivery(request: TestRequest, (headers, body): (Vec<(String, String)>, Vec<u8>)) -> TestRequest {
    headers.into_iter().fold(request.body(body), |request, (name, value)| request.header(&name, value))
}

/// A signed webhook delivery to ShopKit's endpoint ([`WEBHOOK_PATH`]). Await it to send.
pub fn send_webhook(
    app: &impl MakesHttpRequests,
    topic: &str,
    shop: &str,
    webhook_id: &str,
    body: &Value,
) -> TestRequest {
    app.post(WEBHOOK_PATH).webhook(topic, shop, webhook_id, body)
}
