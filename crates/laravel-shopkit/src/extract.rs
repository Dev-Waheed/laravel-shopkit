//! Extractors that establish which shop a request is for.
//!
//! The shop always comes from something Shopify signed: the session token's `dest`
//! claim, or a signed app proxy query. If the request also names a shop some other way
//! (a `shop` query parameter or an `X-Shop-Domain` header) and it differs, the request
//! is refused with 403, so application code cannot be tricked into mixing shops.

use laravel::axum::extract::FromRequestParts;
use laravel::axum::http::request::Parts;
use laravel::axum::http::{HeaderValue, Method, StatusCode, header};
use laravel::axum::response::{Html, IntoResponse, Response};
use serde_json::json;
use shopkit_core::manager::TokenError;
use shopkit_core::oauth::ExchangeError;
use shopkit_core::redirect::strip_id_token;
use shopkit_core::session_token::SessionClaims;
use shopkit_core::shop::ShopDomain;
use shopkit_core::signatures::verify_app_proxy;
use shopkit_core::{AdminClient, OnlineToken, Secret};

use laravel::container::Inject;

use crate::clock::unix_now;
use crate::service::ShopKit;

/// The message for requests without a usable session token.
pub(crate) const MISSING_TOKEN: &str =
    "Missing session token. In POS, getSessionToken() returns undefined when the logged-in user lacks app permissions.";

/// JavaScript sends these when a token call returned nothing.
pub(crate) fn is_placeholder_token(token: &str) -> bool {
    matches!(token, "" | "undefined" | "null")
}

/// The header App Bridge looks for to fetch a new session token and retry.
pub const RETRY_HEADER: &str = "X-Shopify-Retry-Invalid-Session-Request";

fn query_pairs(parts: &Parts) -> Vec<(String, String)> {
    parts.uri.query().map(|q| url::form_urlencoded::parse(q.as_bytes()).into_owned().collect()).unwrap_or_default()
}

fn query_value(pairs: &[(String, String)], key: &str) -> Option<String> {
    pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
}

pub(crate) fn unauthorized_response(message: &str) -> Response {
    unauthorized(message)
}

pub(crate) fn unauthorized(message: &str) -> Response {
    let mut response = (StatusCode::UNAUTHORIZED, laravel::axum::Json(json!({ "message": message }))).into_response();
    response.headers_mut().insert(RETRY_HEADER, HeaderValue::from_static("1"));
    response
}

pub(crate) fn status(code: StatusCode, message: &str) -> Response {
    (code, laravel::axum::Json(json!({ "message": message }))).into_response()
}

pub(crate) async fn service() -> Result<Inject<ShopKit>, Response> {
    laravel::resolve::<ShopKit>().await.map_err(|error| {
        tracing::error!(%error, "ShopKit service is not available");
        status(StatusCode::INTERNAL_SERVER_ERROR, "ShopKit is not configured")
    })
}

/// Refuses requests that name a shop other than the verified one.
fn check_conflicting_shop(parts: &Parts, pairs: &[(String, String)], verified: &ShopDomain) -> Result<(), Response> {
    let named = [
        query_value(pairs, "shop"),
        parts.headers.get("x-shop-domain").and_then(|v| v.to_str().ok()).map(str::to_owned),
        parts.headers.get("x-shopify-shop-domain").and_then(|v| v.to_str().ok()).map(str::to_owned),
    ];
    for candidate in named.into_iter().flatten() {
        match ShopDomain::parse(&candidate) {
            Ok(shop) if &shop == verified => {}
            _ => return Err(status(StatusCode::FORBIDDEN, "The request names a different shop")),
        }
    }
    Ok(())
}

fn token_error_response(error: &TokenError) -> Response {
    match error {
        TokenError::Exchange(ExchangeError::InvalidSubjectToken) => unauthorized("Session token expired"),
        TokenError::ReauthorizationRequired(_) | TokenError::NotInstalled(_) => {
            unauthorized("The app needs to be re-authorized")
        }
        other => {
            tracing::error!(error = %other, "ShopKit could not get an access token");
            status(StatusCode::BAD_GATEWAY, "Could not reach Shopify")
        }
    }
}

/// A request from the embedded app, authenticated by its session token.
///
/// Reads the token from `Authorization: Bearer <token>`, or from the `id_token` query
/// parameter on `GET` requests. Makes sure the shop has a fresh offline token, running a
/// token exchange on first use. Rejects with `401` and the App Bridge retry header when
/// the token is missing, invalid or expired.
///
/// ```ignore
/// pub async fn products(shop: VerifiedShop) -> laravel::Result<Json<Value>> {
///     let data = shop.admin().graphql("{ products(first: 5) { nodes { title } } }").send().await?;
///     Ok(Json(data.data))
/// }
/// ```
#[derive(Debug, Clone)]
pub struct VerifiedShop {
    claims: SessionClaims,
    session_token: Secret,
    admin: AdminClient,
    newly_installed: bool,
}

impl VerifiedShop {
    /// The shop.
    pub fn shop(&self) -> &ShopDomain {
        &self.claims.shop
    }

    /// The staff member's user ID, from the session token.
    pub fn user_id(&self) -> Option<&str> {
        self.claims.user_id.as_deref()
    }

    /// The verified session token claims.
    pub fn claims(&self) -> &SessionClaims {
        &self.claims
    }

    /// A GraphQL Admin API client for this shop, using its offline token.
    pub fn admin(&self) -> &AdminClient {
        &self.admin
    }

    /// Whether this request performed the shop's first token exchange.
    pub fn newly_installed(&self) -> bool {
        self.newly_installed
    }

    /// The staff member's online token, for apps that need user-level access.
    pub async fn online_token(&self) -> Result<OnlineToken, TokenError> {
        let shopkit = laravel::resolve::<ShopKit>()
            .await
            .map_err(|e| TokenError::Store(shopkit_core::tokens::StoreError::msg(e.to_string())))?;
        shopkit.manager.online(&self.claims, self.session_token.expose()).await
    }

    /// A GraphQL and REST Admin API client that acts as the staff member, using their
    /// online token (exchanged on first use). Calls are limited to what both the app and
    /// that staff member may do. The online token is not refreshed by the client: get a
    /// new one per request, as here.
    pub async fn admin_online(&self) -> Result<AdminClient, TokenError> {
        let shopkit = laravel::resolve::<ShopKit>()
            .await
            .map_err(|e| TokenError::Store(shopkit_core::tokens::StoreError::msg(e.to_string())))?;
        let token = shopkit.manager.online(&self.claims, self.session_token.expose()).await?;
        Ok(shopkit.admin_with_token(self.shop(), token.access_token))
    }

    async fn from_token(parts: &Parts, pairs: &[(String, String)], token: &str) -> Result<Self, Response> {
        let shopkit = service().await?;
        let claims = shopkit.app_config().verify_session_token(token, unix_now()).map_err(|reason| {
            tracing::debug!(%reason, "session token rejected");
            unauthorized("Invalid session token")
        })?;
        check_conflicting_shop(parts, pairs, &claims.shop)?;

        let installed = shopkit.manager.ensure_installed(&claims, token).await.map_err(|e| token_error_response(&e))?;
        if installed.newly_installed {
            crate::install::after_install(&shopkit, &claims.shop).await;
        }
        let admin = shopkit.admin_for_installed(&claims.shop);
        Ok(Self { claims, session_token: Secret::new(token), admin, newly_installed: installed.newly_installed })
    }
}

impl<S: Send + Sync> FromRequestParts<S> for VerifiedShop {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        let pairs = query_pairs(parts);
        let bearer = parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer ").or_else(|| v.strip_prefix("bearer ")))
            .map(str::trim)
            .filter(|t| !is_placeholder_token(t))
            .map(str::to_owned);
        let token = match bearer {
            Some(token) => token,
            None if parts.method == Method::GET => {
                query_value(&pairs, "id_token").ok_or_else(|| unauthorized(MISSING_TOKEN))?
            }
            None => return Err(unauthorized(MISSING_TOKEN)),
        };
        Self::from_token(parts, &pairs, &token).await
    }
}

/// A full page load inside the Shopify admin iframe.
///
/// Use this on the route that serves your app's HTML (usually `/`). It verifies the
/// `id_token` Shopify adds to the URL. When the token is missing or stale, it answers
/// with ShopKit's bounce page, which loads App Bridge, gets a fresh token and reloads
/// the same URL. When the app is opened outside the admin, it redirects into the admin.
#[derive(Debug, Clone)]
pub struct EmbeddedPage {
    /// The verified shop.
    pub shop: VerifiedShop,
    /// The `host` parameter App Bridge uses, when present.
    pub host: Option<String>,
}

impl<S: Send + Sync> FromRequestParts<S> for EmbeddedPage {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        let shopkit = service().await?;
        let pairs = query_pairs(parts);
        let shop_param = query_value(&pairs, "shop").and_then(|s| ShopDomain::parse(&s).ok());
        let embedded = query_value(&pairs, "embedded").as_deref() == Some("1");

        if !embedded && let Some(shop) = &shop_param {
            // Opened outside the admin: send the merchant into the admin, where the app
            // loads embedded. The target is always the shop's own admin.
            let target = format!("https://{}/admin/apps/{}", shop.as_str(), shopkit.app_config().client_id_for(shop));
            return Err(top_level_redirect(&target));
        }

        let Some(token) = query_value(&pairs, "id_token") else {
            if shop_param.is_none() && !embedded {
                // Opened directly with no shop at all: ask which store to install on.
                return Err(login_page(&shopkit));
            }
            return Err(bounce(parts, &shopkit));
        };
        match VerifiedShop::from_token(parts, &pairs, &token).await {
            Ok(shop) => {
                shopkit.hooks.run_login(crate::service::InstallEvent { shop: shop.shop().clone() }).await;
                crate::install::sync_webhooks_if_moved(&shopkit, shop.shop()).await;
                #[cfg(feature = "legacy-billing")]
                if let Some(plan) = &shopkit.hooks.billing_on_install
                    && let Some(response) = crate::billing::routes::charge_if_unpaid(&shopkit, &shop, plan).await
                {
                    return Err(response);
                }
                Ok(Self { shop, host: query_value(&pairs, "host") })
            }
            Err(response) if response.status() == StatusCode::UNAUTHORIZED => Err(bounce(parts, &shopkit)),
            Err(response) => Err(response),
        }
    }
}

pub(crate) fn escape_html(value: &str) -> String {
    value.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Sends the browser to the bounce page with `shopify-reload` set to this same URL
/// (without its stale `id_token`). App Bridge on the bounce page fetches a fresh session
/// token and loads that URL with it.
fn bounce(parts: &Parts, shopkit: &ShopKit) -> Response {
    let query = strip_id_token(parts.uri.query().unwrap_or_default());
    let base = shopkit.app_config().app_url.as_str().trim_end_matches('/');
    let path = parts.uri.path();
    let reload = if query.is_empty() { format!("{base}{path}") } else { format!("{base}{path}?{query}") };
    let mut params = url::form_urlencoded::Serializer::new(String::new());
    for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
        if key == "shop" || key == "host" {
            params.append_pair(&key, &value);
        }
    }
    params.append_pair("shopify-reload", &reload);
    let location = format!("{}?{}", crate::routes::bounce_path(&shopkit.settings.route_prefix), params.finish());
    let mut response = (StatusCode::FOUND, [(header::LOCATION, location)]).into_response();
    response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// The bounce page's HTML: App Bridge with the app's API key. App Bridge reads the
/// `shopify-reload` parameter of the page URL itself.
pub(crate) fn bounce_page(api_key: &str) -> Response {
    let html = format!(
        "<!DOCTYPE html>\n<html><head>\n<meta charset=\"utf-8\">\n{}\n</head><body></body></html>",
        crate::app_bridge::app_bridge_head(api_key)
    );
    let mut response = Html(html).into_response();
    response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// The install page shown when the app is opened outside Shopify with no shop. It asks
/// for the store and starts the authorization code install.
fn login_page(shopkit: &ShopKit) -> Response {
    let action = format!("/api{}", crate::auth::begin_path(&shopkit.settings.route_prefix));
    if let Some(render) = &shopkit.hooks.login_page {
        return Html(render(&action)).into_response();
    }
    let html = format!(
        r#"<!DOCTYPE html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
<title>Install</title>
<style>body{{font-family:system-ui,sans-serif;display:grid;place-items:center;min-height:100vh;margin:0;background:#f6f6f7;color:#202223}}
form{{background:#fff;padding:2rem;border-radius:12px;box-shadow:0 1px 3px rgba(0,0,0,.12);width:min(360px,90vw)}}
label{{display:block;font-weight:600;margin-bottom:.5rem}}input{{width:100%;box-sizing:border-box;padding:.6rem;border:1px solid #8c9196;border-radius:8px;font-size:1rem}}
button{{margin-top:1rem;width:100%;padding:.7rem;border:0;border-radius:8px;background:#303030;color:#fff;font-size:1rem;cursor:pointer}}</style>
</head><body><form method="get" action="{action}">
<label for="shop">Store domain</label>
<input id="shop" name="shop" placeholder="your-store.myshopify.com" required pattern="[a-zA-Z0-9][a-zA-Z0-9-]*\.myshopify\.com" autocomplete="off">
<button type="submit">Install</button>
</form></body></html>"#,
        action = escape_html(&action),
    );
    Html(html).into_response()
}

/// A custom (single-store) app's Admin API client, configured by `SHOPIFY_SHOP_DOMAIN`
/// and `SHOPIFY_ACCESS_TOKEN`. Answers `500` when those are not set.
///
/// Custom apps have no session token, so protect these routes with your own auth.
#[derive(Debug, Clone)]
pub struct SingleStore(pub AdminClient);

impl<S: Send + Sync> FromRequestParts<S> for SingleStore {
    type Rejection = Response;

    async fn from_request_parts(_parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        let shopkit = service().await?;
        shopkit.single_store_admin().map(Self).ok_or_else(|| {
            tracing::error!("SingleStore needs SHOPIFY_SHOP_DOMAIN and SHOPIFY_ACCESS_TOKEN");
            status(StatusCode::INTERNAL_SERVER_ERROR, "The store is not configured")
        })
    }
}

/// A page that sends the browser's top-level window to `url`. Use it for Shopify pages
/// that cannot load inside the admin iframe, such as plan confirmation.
pub fn top_level_redirect(url: &str) -> Response {
    let json_url = serde_json::to_string(url).unwrap_or_else(|_| "\"/\"".to_owned()).replace('<', "\\u003c");
    let html = format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"></head><body><script>window.open({json_url}, \"_top\");</script></body></html>"
    );
    Html(html).into_response()
}

/// A request that came through the app proxy, with a verified signature and a fresh
/// timestamp. `logged_in_customer_id` is set by Shopify for logged-in customers; still
/// check that the customer owns whatever data they ask for.
#[derive(Debug, Clone)]
pub struct AppProxy {
    /// The shop.
    pub shop: ShopDomain,
    /// The logged-in customer, if any.
    pub logged_in_customer_id: Option<String>,
    /// The proxy prefix, such as `/apps/reviews`.
    pub path_prefix: Option<String>,
}

impl AppProxy {
    /// A GraphQL client for the shop, when the app is installed there.
    pub async fn admin(&self) -> laravel::Result<AdminClient> {
        Ok(laravel::resolve::<ShopKit>().await?.admin_for_installed(&self.shop))
    }
}

/// An app proxy answer that Shopify renders as Liquid inside the store's theme
/// (`Content-Type: application/liquid`). Escape anything a customer supplied before
/// putting it in `body`: Liquid in it would run in the storefront.
///
/// Source: <https://shopify.dev/docs/apps/build/online-store/app-proxies>
///
/// ```ignore
/// pub async fn reviews(_proxy: AppProxy) -> Response {
///     shopkit::liquid("<h1>Reviews for {{ shop.name }}</h1>")
/// }
/// ```
pub fn liquid(body: impl Into<String>) -> Response {
    ([(header::CONTENT_TYPE, HeaderValue::from_static("application/liquid"))], body.into()).into_response()
}

impl<S: Send + Sync> FromRequestParts<S> for AppProxy {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        let shopkit = service().await?;
        let pairs = query_pairs(parts);
        let config = shopkit.app_config();
        verify_app_proxy(&config.signing_secrets(), &pairs, unix_now(), Some(config.signed_request_max_age_secs))
            .map_err(|_| status(StatusCode::UNAUTHORIZED, "Invalid proxy signature"))?;
        let shop = query_value(&pairs, "shop")
            .and_then(|s| ShopDomain::parse(&s).ok())
            .ok_or_else(|| status(StatusCode::BAD_REQUEST, "Missing shop"))?;
        Ok(Self {
            shop,
            logged_in_customer_id: query_value(&pairs, "logged_in_customer_id").filter(|v| !v.is_empty()),
            path_prefix: query_value(&pairs, "path_prefix"),
        })
    }
}
