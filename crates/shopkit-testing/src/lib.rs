//! # ShopKit testing helpers
//!
//! - [`FakeShopify`]: an in-process HTTP server that plays Shopify's token endpoint and
//!   GraphQL Admin API, with counters and switches for refresh races, throttling and
//!   expired tokens.
//! - [`mint_session_token`], [`signed_webhook`], [`signed_proxy_query`] and
//!   [`signed_oauth_query`]: build signed inputs for your own tests.
//!
//! - [`install_shop`]: give a shop an offline token, as if it had just installed the app.
//! - With the `laravel` feature, [`laravel`]: act as an installed shop and send signed
//!   webhooks from Laravel Rust app tests.
//!
//! Nothing here talks to the real Shopify.

#![allow(clippy::unwrap_used)]

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::extract::{Form, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use serde_json::{Value, json};
use shopkit_core::config::AppConfig;
use shopkit_core::secret::Secret;
use shopkit_core::session_token::sign_hs256;
use shopkit_core::signatures::{sign_app_proxy, sign_oauth_query, sign_webhook};
use url::Url;

#[cfg(feature = "laravel")]
pub mod laravel;

/// The client ID every helper uses unless told otherwise.
pub const CLIENT_ID: &str = "test-client-id";
/// The client secret every helper uses unless told otherwise.
pub const CLIENT_SECRET: &str = "test-client-secret";
/// A second app's client ID, for per-shop app tests.
pub const SECOND_CLIENT_ID: &str = "second-client-id";
/// A second app's client secret.
pub const SECOND_CLIENT_SECRET: &str = "second-client-secret";
/// The online access token the fake issues for every staff member.
pub const ONLINE_ACCESS_TOKEN: &str = "shpua_online";

/// Builds a checkout, customer account or POS extension token: `dest` is a bare host,
/// there is no `iss`, and `sub` is the customer's GID when given.
pub fn mint_extension_token(shop: &str, customer_gid: Option<&str>, now: i64, ttl_secs: i64) -> String {
    let mut claims = json!({
        "dest": shop,
        "aud": CLIENT_ID,
        "exp": now + ttl_secs,
        "nbf": now - 1,
        "iat": now - 1,
        "jti": format!("ext-{now}"),
    });
    if let Some(sub) = customer_gid {
        claims["sub"] = json!(sub);
    }
    sign_hs256(&claims, CLIENT_SECRET)
}

/// Builds a POS UI extension token, as `shopify.session.getSessionToken()` returns it: a
/// Shopify OpenID Connect ID token for the logged-in user (same shape as an admin token).
pub fn mint_pos_token(shop: &str, user_id: &str, now: i64, ttl_secs: i64) -> String {
    mint_session_token(shop, user_id, now, ttl_secs)
}

/// The headers and body of a signed Shopify Flow action request.
pub fn signed_flow_action(
    shop: &str,
    handle: &str,
    run_id: &str,
    properties: &Value,
) -> (Vec<(String, String)>, Vec<u8>) {
    let body = json!({
        "shop_id": 1,
        "shopify_domain": shop,
        "action_run_id": run_id,
        "handle": handle,
        "properties": properties,
    })
    .to_string()
    .into_bytes();
    let hmac = sign_webhook(&Secret::new(CLIENT_SECRET), &body);
    (vec![("X-Shopify-Hmac-Sha256".to_owned(), hmac), ("Content-Type".to_owned(), "application/json".to_owned())], body)
}

/// Builds a signed session token for `shop`, as App Bridge would.
pub fn mint_session_token(shop: &str, user_id: &str, now: i64, ttl_secs: i64) -> String {
    mint_session_token_with(CLIENT_ID, CLIENT_SECRET, shop, user_id, now, ttl_secs)
}

/// [`mint_session_token`] with explicit credentials.
pub fn mint_session_token_with(
    client_id: &str,
    secret: &str,
    shop: &str,
    user_id: &str,
    now: i64,
    ttl_secs: i64,
) -> String {
    sign_hs256(
        &json!({
            "iss": format!("https://{shop}/admin"),
            "dest": format!("https://{shop}"),
            "aud": client_id,
            "sub": user_id,
            "exp": now + ttl_secs,
            "nbf": now - 1,
            "iat": now - 1,
            "jti": format!("jti-{now}-{user_id}"),
            "sid": format!("sid-{user_id}"),
        }),
        secret,
    )
}

/// Installs `shop` through `manager`: mints a session token, runs the token exchange
/// against the fake Shopify that `manager` points at, and stores the expiring offline
/// token. Afterwards `AdminClient::for_established_shop` and ShopKit's
/// `admin_for_installed` work for the shop. Uses [`CLIENT_ID`] and [`CLIENT_SECRET`].
///
/// Only the tokens are created; install hooks do not run. In a Laravel app test, call it
/// inside `app.scope(..)` with `ShopKit::tokens()`.
///
/// # Panics
///
/// When the session token is refused or the exchange fails.
pub async fn install_shop(
    manager: &shopkit_core::TokenManager,
    shop: &shopkit_core::ShopDomain,
) -> shopkit_core::OfflineToken {
    let now = manager.now();
    let token = mint_session_token(shop.as_str(), "1", now, 60);
    let claims = manager.config().session_token_verifier().verify(&token, now).unwrap();
    manager.ensure_installed(&claims, &token).await.unwrap().token
}

/// The headers and body of a signed webhook delivery.
pub fn signed_webhook(topic: &str, shop: &str, webhook_id: &str, body: &Value) -> (Vec<(String, String)>, Vec<u8>) {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    signed_webhook_at(topic, shop, webhook_id, body, now)
}

/// [`signed_webhook`] with `X-Shopify-Triggered-At` set to `triggered_at` (unix seconds),
/// for testing late or out-of-order deliveries.
pub fn signed_webhook_at(
    topic: &str,
    shop: &str,
    webhook_id: &str,
    body: &Value,
    triggered_at: i64,
) -> (Vec<(String, String)>, Vec<u8>) {
    let bytes = body.to_string().into_bytes();
    let hmac = sign_webhook(&Secret::new(CLIENT_SECRET), &bytes);
    let headers = vec![
        ("X-Shopify-Hmac-Sha256".to_owned(), hmac),
        ("X-Shopify-Topic".to_owned(), topic.to_owned()),
        ("X-Shopify-Shop-Domain".to_owned(), shop.to_owned()),
        ("X-Shopify-Webhook-Id".to_owned(), webhook_id.to_owned()),
        ("X-Shopify-Event-Id".to_owned(), format!("event-{webhook_id}")),
        ("X-Shopify-API-Version".to_owned(), "2026-10".to_owned()),
        ("X-Shopify-Triggered-At".to_owned(), rfc3339(triggered_at)),
        ("Content-Type".to_owned(), "application/json".to_owned()),
    ];
    (headers, bytes)
}

/// Unix seconds as `YYYY-MM-DDTHH:MM:SSZ` (Howard Hinnant's civil-from-days).
fn rfc3339(unix: i64) -> String {
    let days = unix.div_euclid(86_400);
    let secs = unix.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z", secs / 3600, secs % 3600 / 60, secs % 60)
}

fn encode(params: &[(String, String)]) -> String {
    url::form_urlencoded::Serializer::new(String::new()).extend_pairs(params).finish()
}

/// A signed app proxy query string for `shop` at `timestamp`.
pub fn signed_proxy_query(shop: &str, timestamp: i64, extra: &[(&str, &str)]) -> String {
    let mut params: Vec<(String, String)> = vec![
        ("shop".into(), shop.into()),
        ("path_prefix".into(), "/apps/shopkit".into()),
        ("timestamp".into(), timestamp.to_string()),
    ];
    params.extend(extra.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())));
    let signature = sign_app_proxy(&Secret::new(CLIENT_SECRET), &params);
    params.push(("signature".into(), signature));
    encode(&params)
}

/// A signed OAuth redirect query string for `shop` at `timestamp`.
pub fn signed_oauth_query(shop: &str, timestamp: i64, extra: &[(&str, &str)]) -> String {
    let mut params: Vec<(String, String)> =
        vec![("shop".into(), shop.into()), ("timestamp".into(), timestamp.to_string())];
    params.extend(extra.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())));
    let hmac = sign_oauth_query(&Secret::new(CLIENT_SECRET), &params);
    params.push(("hmac".into(), hmac));
    encode(&params)
}

type Responder = Arc<dyn Fn(&str, &Value) -> Value + Send + Sync>;

/// A REST request seen by [`FakeShopify`].
#[derive(Debug, Clone)]
pub struct RestCall {
    /// HTTP method.
    pub method: String,
    /// Shop domain.
    pub shop: String,
    /// Path after `/admin/api/<version>/`, without `.json`.
    pub path: String,
    /// Query parameters.
    pub query: HashMap<String, String>,
    /// JSON body.
    pub body: Value,
}

/// What [`FakeShopify`] answers to a REST call: status, body and an optional `Link` header.
pub type RestReply = (u16, Value, Option<String>);

type RestResponder = Arc<dyn Fn(&RestCall) -> RestReply + Send + Sync>;

#[derive(Default)]
struct ShopState {
    access_token: Option<String>,
    refresh_token: Option<String>,
    access_valid: bool,
    issued: usize,
    /// The legacy token this shop was migrated from and what Shopify answered, replayed
    /// for a retry with the same legacy token (Shopify honours that for seven days).
    migrated_from: Option<(String, Value)>,
    /// Application-only tokens issued for this shop. They work alongside the offline token.
    app_only_tokens: Vec<String>,
}

struct Inner {
    shops: Mutex<HashMap<String, ShopState>>,
    exchanges: AtomicUsize,
    refreshes: AtomicUsize,
    graphql_calls: AtomicUsize,
    throttle_next: AtomicUsize,
    refresh_delay_ms: AtomicUsize,
    responder: Mutex<Responder>,
    rest_responder: Mutex<RestResponder>,
    rest_calls: Mutex<Vec<RestCall>>,
    last_variables: Mutex<Option<Value>>,
    app_keys: Mutex<HashMap<String, p256::ecdsa::VerifyingKey>>,
    used_jti: Mutex<std::collections::HashSet<String>>,
    app_only_issued: AtomicUsize,
}

/// A fake Shopify for tests. Every shop is served from one base URL; ShopKit sends
/// the shop in the `x-shopkit-shop` header when `AppConfig::shop_base_override` is set.
#[derive(Clone)]
pub struct FakeShopify {
    inner: Arc<Inner>,
    base: Url,
}

impl std::fmt::Debug for FakeShopify {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FakeShopify").field("base", &self.base.as_str()).finish()
    }
}

impl FakeShopify {
    /// Starts the server on a random local port.
    pub async fn start() -> Self {
        let inner = Arc::new(Inner {
            app_keys: Mutex::default(),
            used_jti: Mutex::default(),
            app_only_issued: AtomicUsize::new(0),
            shops: Mutex::default(),
            exchanges: AtomicUsize::new(0),
            refreshes: AtomicUsize::new(0),
            graphql_calls: AtomicUsize::new(0),
            throttle_next: AtomicUsize::new(0),
            refresh_delay_ms: AtomicUsize::new(20),
            responder: Mutex::new(Arc::new(|shop, _| json!({ "shop": { "myshopifyDomain": shop } }))),
            rest_responder: Mutex::new(Arc::new(|call| (200, json!({ "shop": { "domain": call.shop } }), None))),
            rest_calls: Mutex::default(),
            last_variables: Mutex::default(),
        });
        let app = Router::new()
            .route("/admin/oauth/access_token", post(token_endpoint))
            .route("/admin/api/{version}/graphql.json", post(graphql_endpoint))
            .route("/admin/api/{version}/{*path}", axum::routing::any(rest_endpoint))
            .with_state(inner.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.ok();
        });
        Self { inner, base: Url::parse(&format!("http://{address}")).unwrap() }
    }

    /// The server's base URL.
    pub fn base_url(&self) -> &Url {
        &self.base
    }

    /// An [`AppConfig`] pointed at this server, using [`CLIENT_ID`] and [`CLIENT_SECRET`].
    pub fn app_config(&self) -> AppConfig {
        let mut config = AppConfig::new(CLIENT_ID, CLIENT_SECRET, Url::parse("https://app.example").unwrap());
        config.shop_base_override = Some(self.base.clone());
        config
    }

    /// Number of token exchanges served.
    pub fn exchanges(&self) -> usize {
        self.inner.exchanges.load(Ordering::SeqCst)
    }

    /// Number of refreshes served (successful or not).
    pub fn refreshes(&self) -> usize {
        self.inner.refreshes.load(Ordering::SeqCst)
    }

    /// Number of GraphQL requests served.
    pub fn graphql_calls(&self) -> usize {
        self.inner.graphql_calls.load(Ordering::SeqCst)
    }

    /// The variables of the last GraphQL request.
    pub fn last_variables(&self) -> Option<Value> {
        self.inner.last_variables.lock().unwrap().clone()
    }

    /// Makes the next `n` GraphQL requests fail with `THROTTLED`.
    pub fn throttle_next(&self, n: usize) {
        self.inner.throttle_next.store(n, Ordering::SeqCst);
    }

    /// Registers an app public key (a JWK, as `AppKey::public_jwk` returns), as you would
    /// in the Dev Dashboard, so application-only token requests signed with it succeed.
    pub fn register_app_key(&self, jwk: &Value) {
        use base64::Engine;
        let decode = |field: &str| {
            base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(jwk[field].as_str().unwrap_or_default()).unwrap()
        };
        let mut sec1 = vec![4u8];
        sec1.extend(decode("x"));
        sec1.extend(decode("y"));
        let key = p256::ecdsa::VerifyingKey::from_sec1_bytes(&sec1).unwrap();
        self.inner.app_keys.lock().unwrap().insert(jwk["kid"].as_str().unwrap_or_default().to_owned(), key);
    }

    /// How many application-only tokens were issued.
    pub fn app_only_issued(&self) -> usize {
        self.inner.app_only_issued.load(Ordering::SeqCst)
    }

    /// Makes the shop's refresh token unusable, as when it expired or was lost.
    pub fn revoke_refresh_token(&self, shop: &str) {
        if let Some(state) = self.inner.shops.lock().unwrap().get_mut(shop) {
            state.refresh_token = None;
        }
    }

    /// Makes the shop's current access token invalid, so the next GraphQL call gets 401.
    pub fn revoke_access_token(&self, shop: &str) {
        if let Some(state) = self.inner.shops.lock().unwrap().get_mut(shop) {
            state.access_valid = false;
        }
    }

    /// The access token Shopify currently accepts for a shop.
    pub fn current_access_token(&self, shop: &str) -> Option<String> {
        self.inner.shops.lock().unwrap().get(shop).and_then(|s| s.access_token.clone())
    }

    /// Issues a legacy non-expiring offline token for a shop, as an app installed before
    /// expiring tokens would have. Returns the token.
    pub fn seed_legacy_token(&self, shop: &str) -> String {
        issue(&self.inner, shop, false)["access_token"].as_str().unwrap().to_owned()
    }

    /// Sets how GraphQL `data` is produced from `(shop, request body)`.
    pub fn respond_with(&self, responder: impl Fn(&str, &Value) -> Value + Send + Sync + 'static) {
        *self.inner.responder.lock().unwrap() = Arc::new(responder);
    }

    /// Sets how REST calls are answered.
    pub fn respond_rest_with(&self, responder: impl Fn(&RestCall) -> RestReply + Send + Sync + 'static) {
        *self.inner.rest_responder.lock().unwrap() = Arc::new(responder);
    }

    /// Every REST call received so far.
    pub fn rest_calls(&self) -> Vec<RestCall> {
        self.inner.rest_calls.lock().unwrap().clone()
    }

    /// Delay added to every refresh, to widen race windows in tests.
    pub fn set_refresh_delay(&self, delay: Duration) {
        self.inner.refresh_delay_ms.store(delay.as_millis() as usize, Ordering::SeqCst);
    }
}

fn error(status: StatusCode, code: &str) -> Response {
    (status, axum::Json(json!({ "error": code }))).into_response()
}

fn issue(inner: &Inner, shop: &str, expiring: bool) -> Value {
    let mut shops = inner.shops.lock().unwrap();
    let state = shops.entry(shop.to_owned()).or_default();
    state.issued += 1;
    let access = format!("shpat_{}_{}", shop.split('.').next().unwrap_or("x"), state.issued);
    state.access_token = Some(access.clone());
    state.access_valid = true;
    if expiring {
        let refresh = format!("shprt_{}_{}", shop.split('.').next().unwrap_or("x"), state.issued);
        state.refresh_token = Some(refresh.clone());
        json!({
            "access_token": access,
            "scope": "read_products,write_products",
            "expires_in": 3600,
            "refresh_token": refresh,
            "refresh_token_expires_in": 7_776_000,
        })
    } else {
        state.refresh_token = None;
        json!({ "access_token": access, "scope": "read_products,write_products" })
    }
}

/// `grant_type=client_credentials` with a signed client assertion.
fn app_only_grant(inner: &Inner, shop: &str, form: &HashMap<String, String>) -> Response {
    use base64::Engine;
    use p256::ecdsa::signature::Verifier;
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    if form.contains_key("client_secret")
        || form.get("client_assertion_type").map(String::as_str)
            != Some("urn:ietf:params:oauth:client-assertion-type:jwt-bearer")
    {
        return error(StatusCode::BAD_REQUEST, "invalid_request");
    }
    let assertion = form.get("client_assertion").cloned().unwrap_or_default();
    let parts: Vec<&str> = assertion.split('.').collect();
    let (Some(header), Some(claims), Some(signature)) = (parts.first(), parts.get(1), parts.get(2)) else {
        return error(StatusCode::BAD_REQUEST, "invalid_client");
    };
    let header: Value = b64.decode(header).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let claims: Value = b64.decode(claims).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let key = inner.app_keys.lock().unwrap().get(header["kid"].as_str().unwrap_or_default()).cloned();
    let signature = b64.decode(signature).ok().and_then(|b| p256::ecdsa::Signature::from_slice(&b).ok());
    let verified = match (key, signature) {
        (Some(key), Some(signature)) => key.verify(format!("{}.{}", parts[0], parts[1]).as_bytes(), &signature).is_ok(),
        _ => false,
    };
    let client_id = form.get("client_id").cloned().unwrap_or_default();
    if !verified
        || header["alg"] != "ES256"
        || claims["iss"] != client_id.as_str()
        || claims["sub"] != client_id.as_str()
        || claims["aud"] != format!("https://{shop}/admin/oauth/access_token").as_str()
        || claims["exp"].as_i64().unwrap_or(0) - claims["iat"].as_i64().unwrap_or(0) > 300
    {
        return error(StatusCode::UNAUTHORIZED, "invalid_client");
    }
    let jti = claims["jti"].as_str().unwrap_or_default().to_owned();
    if jti.is_empty() || !inner.used_jti.lock().unwrap().insert(jti) {
        return error(StatusCode::BAD_REQUEST, "invalid_grant");
    }
    let mut shops = inner.shops.lock().unwrap();
    let Some(state) = shops.get_mut(shop) else { return error(StatusCode::BAD_REQUEST, "invalid_grant") };
    let n = inner.app_only_issued.fetch_add(1, Ordering::SeqCst) + 1;
    let token = format!("shpat_apponly_{}_{n}", shop.split('.').next().unwrap_or("x"));
    state.app_only_tokens.push(token.clone());
    axum::Json(json!({ "access_token": token, "scope": "read_products,write_products", "expires_in": 3599 }))
        .into_response()
}

async fn token_endpoint(
    State(inner): State<Arc<Inner>>,
    headers: HeaderMap,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    let shop = headers.get("x-shopkit-shop").and_then(|v| v.to_str().ok()).unwrap_or_default().to_owned();
    if form.get("grant_type").map(String::as_str) == Some("client_credentials") {
        return app_only_grant(&inner, &shop, &form);
    }
    let credentials = (form.get("client_id").map(String::as_str), form.get("client_secret").map(String::as_str));
    if credentials != (Some(CLIENT_ID), Some(CLIENT_SECRET))
        && credentials != (Some(SECOND_CLIENT_ID), Some(SECOND_CLIENT_SECRET))
    {
        return error(StatusCode::UNAUTHORIZED, "invalid_client");
    }
    let expiring = form.get("expiring").map(String::as_str) == Some("1");
    match form.get("grant_type").map(String::as_str) {
        Some("urn:ietf:params:oauth:grant-type:token-exchange") => {
            inner.exchanges.fetch_add(1, Ordering::SeqCst);
            let subject = form.get("subject_token").cloned().unwrap_or_default();
            match form.get("subject_token_type").map(String::as_str) {
                Some("urn:ietf:params:oauth:token-type:id_token") => {
                    if subject == "stale" || subject.split('.').count() != 3 {
                        return error(StatusCode::BAD_REQUEST, "invalid_subject_token");
                    }
                    if form.get("requested_token_type").map(String::as_str)
                        == Some("urn:shopify:params:oauth:token-type:online-access-token")
                    {
                        return axum::Json(json!({
                            "access_token": ONLINE_ACCESS_TOKEN,
                            "scope": "read_products",
                            "expires_in": 86_400,
                            "associated_user_scope": "read_products",
                            "associated_user": { "id": 42, "email": "staff@example.com" },
                        }))
                        .into_response();
                    }
                    axum::Json(issue(&inner, &shop, expiring)).into_response()
                }
                Some("urn:shopify:params:oauth:token-type:offline-access-token") => {
                    let (current, replay) = {
                        let shops = inner.shops.lock().unwrap();
                        let state = shops.get(&shop);
                        let replay = state
                            .and_then(|s| s.migrated_from.as_ref())
                            .filter(|(legacy, _)| *legacy == subject)
                            .map(|(_, answer)| answer.clone());
                        (state.and_then(|s| s.access_token.clone()), replay)
                    };
                    if let Some(answer) = replay {
                        return axum::Json(answer).into_response();
                    }
                    if current.as_deref() != Some(subject.as_str()) {
                        return error(StatusCode::BAD_REQUEST, "invalid_subject_token");
                    }
                    let answer = issue(&inner, &shop, true);
                    if let Some(state) = inner.shops.lock().unwrap().get_mut(&shop) {
                        state.migrated_from = Some((subject, answer.clone()));
                    }
                    axum::Json(answer).into_response()
                }
                _ => error(StatusCode::BAD_REQUEST, "invalid_request"),
            }
        }
        Some("refresh_token") => {
            inner.refreshes.fetch_add(1, Ordering::SeqCst);
            let delay = inner.refresh_delay_ms.load(Ordering::SeqCst) as u64;
            tokio::time::sleep(Duration::from_millis(delay)).await;
            let current = inner.shops.lock().unwrap().get(&shop).and_then(|s| s.refresh_token.clone());
            if current.is_none() || current != form.get("refresh_token").cloned() {
                return error(StatusCode::BAD_REQUEST, "invalid_grant");
            }
            axum::Json(issue(&inner, &shop, true)).into_response()
        }
        None if form.contains_key("code") => {
            inner.exchanges.fetch_add(1, Ordering::SeqCst);
            axum::Json(issue(&inner, &shop, expiring)).into_response()
        }
        _ => error(StatusCode::BAD_REQUEST, "unsupported_grant_type"),
    }
}

async fn graphql_endpoint(
    State(inner): State<Arc<Inner>>,
    Path(_version): Path<String>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    inner.graphql_calls.fetch_add(1, Ordering::SeqCst);
    let shop = headers.get("x-shopkit-shop").and_then(|v| v.to_str().ok()).unwrap_or_default().to_owned();
    let token = headers.get("x-shopify-access-token").and_then(|v| v.to_str().ok()).unwrap_or_default();
    let authorized = {
        let shops = inner.shops.lock().unwrap();
        shops.get(&shop).is_some_and(|s| {
            (s.access_valid && s.access_token.as_deref() == Some(token))
                || s.app_only_tokens.iter().any(|t| t == token)
                // The online token the fake issues to every staff member.
                || token == ONLINE_ACCESS_TOKEN
        })
    };
    if !authorized {
        return (StatusCode::UNAUTHORIZED, "[API] Invalid API key or access token").into_response();
    }
    *inner.last_variables.lock().unwrap() = body.get("variables").cloned();
    // A compare-exchange loop rather than `fetch_update`, which newer Rust deprecates
    // in favour of `try_update` (not available on our MSRV).
    let throttled = {
        let mut current = inner.throttle_next.load(Ordering::SeqCst);
        loop {
            if current == 0 {
                break false;
            }
            match inner.throttle_next.compare_exchange(current, current - 1, Ordering::SeqCst, Ordering::SeqCst) {
                Ok(_) => break true,
                Err(actual) => current = actual,
            }
        }
    };
    if throttled {
        return axum::Json(json!({
            "errors": [{ "message": "Throttled", "extensions": { "code": "THROTTLED" } }],
            "extensions": { "cost": {
                "requestedQueryCost": 50,
                "throttleStatus": { "maximumAvailable": 2000.0, "currentlyAvailable": 49.0, "restoreRate": 1000.0 }
            }}
        }))
        .into_response();
    }
    let responder = inner.responder.lock().unwrap().clone();
    axum::Json(json!({
        "data": responder(&shop, &body),
        "extensions": { "cost": {
            "requestedQueryCost": 10,
            "actualQueryCost": 10,
            "throttleStatus": { "maximumAvailable": 2000.0, "currentlyAvailable": 1990.0, "restoreRate": 100.0 }
        }}
    }))
    .into_response()
}

async fn rest_endpoint(
    State(inner): State<Arc<Inner>>,
    Path((_version, path)): Path<(String, String)>,
    method: axum::http::Method,
    axum::extract::Query(query): axum::extract::Query<HashMap<String, String>>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let shop = headers.get("x-shopkit-shop").and_then(|v| v.to_str().ok()).unwrap_or_default().to_owned();
    let token = headers.get("x-shopify-access-token").and_then(|v| v.to_str().ok()).unwrap_or_default();
    let authorized = {
        let shops = inner.shops.lock().unwrap();
        shops.get(&shop).is_some_and(|s| {
            (s.access_valid && s.access_token.as_deref() == Some(token))
                || s.app_only_tokens.iter().any(|t| t == token)
                // The online token the fake issues to every staff member.
                || token == ONLINE_ACCESS_TOKEN
        })
    };
    if !authorized {
        return (StatusCode::UNAUTHORIZED, axum::Json(json!({ "errors": "[API] Invalid API key or access token" })))
            .into_response();
    }
    let call = RestCall {
        method: method.to_string(),
        shop,
        path: path.strip_suffix(".json").unwrap_or(&path).to_owned(),
        query,
        body: serde_json::from_slice(&body).unwrap_or(Value::Null),
    };
    inner.rest_calls.lock().unwrap().push(call.clone());
    let responder = inner.rest_responder.lock().unwrap().clone();
    let (status, body, link) = responder(&call);
    let mut response = (StatusCode::from_u16(status).unwrap_or(StatusCode::OK), axum::Json(body)).into_response();
    response.headers_mut().insert("x-shopify-shop-api-call-limit", axum::http::HeaderValue::from_static("1/40"));
    if let Some(link) = link.and_then(|l| axum::http::HeaderValue::from_str(&l).ok()) {
        response.headers_mut().insert("link", link);
    }
    response
}
