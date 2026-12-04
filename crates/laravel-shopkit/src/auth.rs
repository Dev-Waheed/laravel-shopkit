//! Authorization code install, for apps that are not embedded or are installed from a
//! link outside the Shopify admin. Embedded apps with Shopify managed installation do
//! not need these routes: `VerifiedShop` installs them by token exchange.
//!
//! Source: <https://shopify.dev/docs/apps/build/authentication-authorization/access-tokens/authorization-code-grant>
//!
//! Routes (inside the `api` group, so the full paths start with `/api`):
//! - `GET /api/<prefix>/auth?shop=<shop>.myshopify.com` starts the install.
//! - `GET /api/<prefix>/auth/callback` finishes it. Add this URL to `redirect_urls` in
//!   `shopify.app.toml`.

use laravel::axum::extract::RawQuery;
use laravel::axum::http::{HeaderMap, StatusCode, header};
use laravel::axum::response::{IntoResponse, Response};
use laravel::container::Inject;
use shopkit_core::oauth::authorize_url;
use shopkit_core::shop::ShopDomain;
use shopkit_core::signatures::verify_oauth_query;
use subtle_eq::constant_time_eq;

use crate::clock::unix_now;
use crate::extract::top_level_redirect;
use crate::service::ShopKit;

const STATE_COOKIE: &str = "shopkit_oauth_state";

mod subtle_eq {
    /// Compares two strings in time that depends only on their lengths.
    pub fn constant_time_eq(a: &str, b: &str) -> bool {
        a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
    }
}

/// Path of the install route inside the `api` group.
pub fn begin_path(prefix: &str) -> String {
    format!("/{}/auth", prefix.trim_matches('/'))
}

/// Path of the callback route inside the `api` group.
pub fn callback_path(prefix: &str) -> String {
    format!("/{}/auth/callback", prefix.trim_matches('/'))
}

fn pairs(query: Option<&str>) -> Vec<(String, String)> {
    query.map(|q| url::form_urlencoded::parse(q.as_bytes()).into_owned().collect()).unwrap_or_default()
}

fn value(pairs: &[(String, String)], key: &str) -> Option<String> {
    pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
}

fn callback_url(shopkit: &ShopKit) -> String {
    let base = shopkit.app_config().app_url.as_str().trim_end_matches('/');
    format!("{base}/api{}", callback_path(&shopkit.settings().route_prefix))
}

/// `GET /api/<prefix>/auth?shop=...`: sends the merchant to Shopify's consent screen.
///
/// The shop parameter only chooses which store's consent screen to show; nothing is
/// granted until the signed callback comes back.
pub async fn begin(shopkit: Inject<ShopKit>, RawQuery(query): RawQuery) -> Response {
    let params = pairs(query.as_deref());
    let Some(shop) = value(&params, "shop").and_then(|s| ShopDomain::parse(&s).ok()) else {
        return (StatusCode::BAD_REQUEST, "A valid shop parameter is required").into_response();
    };
    let scopes = shopkit.settings().scopes.trim().to_owned();
    if scopes.is_empty() {
        tracing::error!("SHOPIFY_SCOPES is empty; the authorization code install cannot start");
        return (StatusCode::INTERNAL_SERVER_ERROR, "The app is not configured for installs").into_response();
    }
    let state = laravel::str::random(40);
    let target = authorize_url(shopkit.app_config(), &shop, &scopes, &callback_url(&shopkit), &state);
    let cookie_path = format!("/api{}", callback_path(&shopkit.settings().route_prefix));
    let cookie = format!("{STATE_COOKIE}={state}; Path={cookie_path}; Max-Age=600; HttpOnly; Secure; SameSite=Lax");

    // Inside the admin iframe the consent screen must open in the top window.
    let mut response = if value(&params, "embedded").as_deref() == Some("1") {
        top_level_redirect(&target)
    } else {
        (StatusCode::FOUND, [(header::LOCATION, target)]).into_response()
    };
    if let Ok(cookie) = cookie.parse() {
        response.headers_mut().append(header::SET_COOKIE, cookie);
    }
    response
}

fn cookie_value(headers: &HeaderMap, name: &str) -> Option<String> {
    headers.get_all(header::COOKIE).iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(';')).find_map(|pair| {
        let (key, value) = pair.trim().split_once('=')?;
        (key == name).then(|| value.to_owned())
    })
}

/// `GET /api/<prefix>/auth/callback`: checks the signed redirect and the state cookie,
/// stores an expiring offline token, and opens the app in the shop's admin.
pub async fn callback(shopkit: Inject<ShopKit>, headers: HeaderMap, RawQuery(query): RawQuery) -> Response {
    let params = pairs(query.as_deref());
    let config = shopkit.app_config();
    if verify_oauth_query(&config.signing_secrets(), &params, unix_now(), Some(config.signed_request_max_age_secs))
        .is_err()
    {
        return (StatusCode::UNAUTHORIZED, "Invalid or expired install request").into_response();
    }
    let state_ok = match (value(&params, "state"), cookie_value(&headers, STATE_COOKIE)) {
        (Some(state), Some(cookie)) => constant_time_eq(&state, &cookie),
        _ => false,
    };
    if !state_ok {
        return (StatusCode::FORBIDDEN, "The install request did not start here").into_response();
    }
    let (Some(shop), Some(code)) =
        (value(&params, "shop").and_then(|s| ShopDomain::parse(&s).ok()), value(&params, "code"))
    else {
        return (StatusCode::BAD_REQUEST, "Missing shop or code").into_response();
    };

    let installed = match shopkit.tokens().install_with_code(&shop, &code).await {
        Ok(installed) => installed,
        Err(error) => {
            tracing::error!(%error, %shop, "authorization code exchange failed");
            return (StatusCode::BAD_GATEWAY, "Could not finish the install").into_response();
        }
    };
    if installed.newly_installed {
        crate::install::after_install(&shopkit, &shop).await;
    } else if let Err(error) = crate::store::set_shop_status(&shop, "installed").await {
        tracing::error!(%error, %shop, "could not record the install");
    }

    let target = format!("https://{}/admin/apps/{}", shop.as_str(), config.client_id_for(&shop));
    let mut response = (StatusCode::FOUND, [(header::LOCATION, target)]).into_response();
    let cookie_path = format!("/api{}", callback_path(&shopkit.settings().route_prefix));
    if let Ok(clear) = format!("{STATE_COOKIE}=; Path={cookie_path}; Max-Age=0; HttpOnly; Secure; SameSite=Lax").parse()
    {
        response.headers_mut().append(header::SET_COOKIE, clear);
    }
    response
}
