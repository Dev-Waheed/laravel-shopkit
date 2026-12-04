//! Extractors and helpers for app extensions.
//!
//! | Extension | How it reaches your backend | Use |
//! | --- | --- | --- |
//! | Admin UI extensions (actions, blocks, print) | `fetch` to your app URL; Shopify adds the session token | `VerifiedShop` |
//! | Checkout UI extensions | `fetch` with `Authorization: Bearer <sessionToken.get()>` (needs `network_access`) | [`ExtensionRequest`] |
//! | Customer account UI extensions | Same as checkout | [`ExtensionRequest`] |
//! | POS UI extensions | `fetch` with the session token | [`ExtensionRequest`] |
//! | Theme app extensions | The app proxy | `AppProxy` |
//! | Web pixels | Your own analytics endpoint; settings via [`shopkit_core::extensions::upsert_web_pixel`] | — |
//! | Shopify Flow actions | Signed POST to your runtime URL | [`FlowAction`] |
//! | Shopify Functions | Run on Shopify; no backend calls | [`shopkit_core::extensions::list_functions`] |
//!
//! UI extensions run on `https://extensions.shopifycdn.com`, so ShopKit answers CORS for
//! that origin on `/api/*` (see `SHOPKIT_EXTENSION_CORS`).

use laravel::axum::body::Bytes;
use laravel::axum::extract::{FromRequest, FromRequestParts, Request};
use laravel::axum::http::request::Parts;
use laravel::axum::http::{StatusCode, header};
use laravel::axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use shopkit_core::extensions::{FlowActionRequest, verify_flow_action};
use shopkit_core::session_token::ExtensionClaims;
use shopkit_core::shop::ShopDomain;
use shopkit_core::{AdminClient, extensions as core_ext};

use crate::clock::unix_now;
use crate::extract::{service, status, unauthorized_response};
use crate::service::ShopKit;

/// A request from a checkout, customer account, POS or admin UI extension, verified by
/// its session token.
///
/// Checkout and customer account tokens name the shop in `dest` and, when a customer is
/// logged in and your app may read customers, carry the customer's GID. The token does
/// not prove anything else about the request, so validate inputs as usual.
#[derive(Debug, Clone)]
pub struct ExtensionRequest {
    claims: ExtensionClaims,
}

impl ExtensionRequest {
    /// The shop.
    pub fn shop(&self) -> &ShopDomain {
        &self.claims.shop
    }

    /// The logged-in customer's GID, such as `gid://shopify/Customer/123`.
    pub fn customer_id(&self) -> Option<&str> {
        self.claims.customer_id.as_deref()
    }

    /// The staff member's ID, for tokens from the admin or POS.
    pub fn user_id(&self) -> Option<&str> {
        self.claims.user_id.as_deref()
    }

    /// The token's unique ID, usable as a replay nonce.
    pub fn token_id(&self) -> Option<&str> {
        self.claims.token_id.as_deref()
    }

    /// Whether the token belongs to a staff user (POS or an admin UI extension) rather
    /// than a buyer in checkout or customer accounts.
    pub fn is_staff_token(&self) -> bool {
        self.claims.staff_token
    }

    /// All verified claims.
    pub fn claims(&self) -> &ExtensionClaims {
        &self.claims
    }

    /// A client for the shop, using its offline token. Fails when the app is not installed.
    pub async fn admin(&self) -> laravel::Result<AdminClient> {
        Ok(laravel::resolve::<ShopKit>().await?.admin_for_installed(&self.claims.shop))
    }
}

impl<S: Send + Sync> FromRequestParts<S> for ExtensionRequest {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        let shopkit = service().await?;
        let token = parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer ").or_else(|| v.strip_prefix("bearer ")))
            .map(str::trim)
            .filter(|t| !crate::extract::is_placeholder_token(t))
            .ok_or_else(|| unauthorized_response(crate::extract::MISSING_TOKEN))?;
        let claims = shopkit.app_config().verify_extension_token(token, unix_now()).map_err(|reason| {
            tracing::debug!(%reason, "extension token rejected");
            unauthorized_response("Invalid session token")
        })?;
        Ok(Self { claims })
    }
}

/// A verified request from Shopify Flow to one of your action endpoints.
///
/// Answer `200` when done, `202` to have Flow retry later, `429` with `Retry-After` when
/// busy, or a `4xx` with a `message` key to fail the step with that message. Use
/// [`FlowAction::run_id`] to skip repeats.
#[derive(Debug, Clone)]
pub struct FlowAction {
    /// The verified payload.
    pub request: FlowActionRequest,
    /// The shop.
    pub shop: ShopDomain,
}

impl FlowAction {
    /// The run's ID, for idempotency.
    pub fn run_id(&self) -> Option<&str> {
        self.request.action_run_id.as_deref()
    }

    /// The action's handle.
    pub fn handle(&self) -> Option<&str> {
        self.request.handle.as_deref()
    }

    /// The configured fields.
    pub fn properties(&self) -> &Value {
        &self.request.properties
    }

    /// A client for the shop.
    pub async fn admin(&self) -> laravel::Result<AdminClient> {
        Ok(laravel::resolve::<ShopKit>().await?.admin_for_installed(&self.shop))
    }

    /// A failure response Flow shows to the merchant.
    pub fn fail(message: &str) -> Response {
        (StatusCode::UNPROCESSABLE_ENTITY, laravel::axum::Json(json!({ "message": message }))).into_response()
    }
}

impl<S: Send + Sync> FromRequest<S> for FlowAction {
    type Rejection = Response;

    async fn from_request(request: Request, state: &S) -> Result<Self, Self::Rejection> {
        let shopkit = service().await?;
        let hmac = request.headers().get("x-shopify-hmac-sha256").and_then(|v| v.to_str().ok()).map(str::to_owned);
        let body = Bytes::from_request(request, state)
            .await
            .map_err(|_| status(StatusCode::BAD_REQUEST, "Could not read the request body"))?;
        let parsed = verify_flow_action(shopkit.app_config(), hmac.as_deref(), &body).map_err(|error| match error {
            core_ext::FlowError::Signature(_) => status(StatusCode::UNAUTHORIZED, "Invalid signature"),
            core_ext::FlowError::BadBody => status(StatusCode::BAD_REQUEST, "Invalid Flow payload"),
        })?;
        let shop = parsed.shop().ok_or_else(|| status(StatusCode::BAD_REQUEST, "Invalid shop"))?;
        Ok(Self { request: parsed, shop })
    }
}

impl ShopKit {
    /// A theme editor link that turns on your app embed `handle` for `shop`.
    pub fn enable_app_embed_url(&self, shop: &ShopDomain, handle: &str, template: Option<&str>) -> String {
        core_ext::enable_app_embed_url(shop, self.app_config().client_id_for(shop), handle, template)
    }

    /// A theme editor link that adds your app block `handle` for `shop`.
    pub fn add_app_block_url(
        &self,
        shop: &ShopDomain,
        handle: &str,
        template: Option<&str>,
        target: &core_ext::BlockTarget,
    ) -> String {
        core_ext::add_app_block_url(shop, self.app_config().client_id_for(shop), handle, template, target)
    }
}
