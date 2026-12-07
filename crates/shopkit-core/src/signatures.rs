//! HMAC checks for webhooks, OAuth redirects and app proxy requests.
//!
//! Sources:
//! - Webhooks: <https://shopify.dev/docs/apps/build/webhooks/verify-deliveries> — HMAC-SHA256
//!   of the raw body with the client secret, base64-encoded, in `X-Shopify-Hmac-Sha256`.
//! - OAuth and install redirects: <https://shopify.dev/docs/apps/build/authentication-authorization/access-tokens/authorization-code-grant>
//!   — remove `hmac`, sort the remaining parameters, join `key=value` with `&`, hex HMAC-SHA256.
//! - App proxies: <https://shopify.dev/docs/apps/build/online-store/app-proxies/authenticate-app-proxies>
//!   — remove `signature`, join repeated values with `,`, sort `key=value` pairs and
//!   concatenate them with no separator, hex HMAC-SHA256.
//!
//! Every comparison is constant-time.

use std::collections::BTreeMap;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

use crate::secret::Secret;

type HmacSha256 = Hmac<Sha256>;

/// Why a signature check failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SignatureError {
    /// The signature header or parameter is missing.
    #[error("the request is not signed")]
    Missing,
    /// The signature does not match.
    #[error("the request signature is invalid")]
    Invalid,
    /// The signed timestamp is missing, malformed or outside the allowed window.
    #[error("the signed request is too old or has a bad timestamp")]
    Stale,
}

fn mac(secret: &Secret) -> HmacSha256 {
    HmacSha256::new_from_slice(secret.expose().as_bytes()).expect("HMAC accepts any key length")
}

fn verify_with_any(secrets: &[&Secret], message: &[u8], expected: &[u8]) -> bool {
    secrets.iter().any(|secret| {
        let mut m = mac(secret);
        m.update(message);
        m.verify_slice(expected).is_ok()
    })
}

/// Verifies a webhook delivery. `body` must be the raw request bytes, before any JSON
/// parsing, and `header` the value of `X-Shopify-Hmac-Sha256`.
pub fn verify_webhook(secrets: &[&Secret], body: &[u8], header: Option<&str>) -> Result<(), SignatureError> {
    let header = header.map(str::trim).filter(|h| !h.is_empty()).ok_or(SignatureError::Missing)?;
    let expected = STANDARD.decode(header).map_err(|_| SignatureError::Invalid)?;
    if verify_with_any(secrets, body, &expected) { Ok(()) } else { Err(SignatureError::Invalid) }
}

/// Signs a webhook body the way Shopify does. Used by the testing crate.
pub fn sign_webhook(secret: &Secret, body: &[u8]) -> String {
    let mut m = mac(secret);
    m.update(body);
    STANDARD.encode(m.finalize().into_bytes())
}

fn escape_oauth(value: &str, is_key: bool) -> String {
    let value = value.replace('%', "%25").replace('&', "%26");
    if is_key { value.replace('=', "%3D") } else { value }
}

/// The message Shopify signs for OAuth and install redirects. `params` are the decoded
/// query parameters in any order. `hmac` and `signature` are left out.
pub fn oauth_message(params: &[(String, String)]) -> String {
    let mut grouped: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (key, value) in params {
        if key == "hmac" || key == "signature" {
            continue;
        }
        grouped.entry(key.clone()).or_default().push(value.clone());
    }
    grouped
        .into_iter()
        .map(|(key, values)| {
            if let Some(base) = key.strip_suffix("[]") {
                let list = values.iter().map(|v| format!("\"{v}\"")).collect::<Vec<_>>().join(", ");
                format!("{}=[{list}]", escape_oauth(base, true))
            } else {
                let value = values.iter().map(|v| escape_oauth(v, false)).collect::<Vec<_>>().join(",");
                format!("{}={value}", escape_oauth(&key, true))
            }
        })
        .collect::<Vec<_>>()
        .join("&")
}

/// Verifies the `hmac` parameter of an OAuth or install redirect.
///
/// When `max_age_secs` is set, the signed `timestamp` parameter must be within that many
/// seconds of `now`.
pub fn verify_oauth_query(
    secrets: &[&Secret],
    params: &[(String, String)],
    now: i64,
    max_age_secs: Option<i64>,
) -> Result<(), SignatureError> {
    let provided = params.iter().find(|(k, _)| k == "hmac").map(|(_, v)| v.as_str()).ok_or(SignatureError::Missing)?;
    let expected = hex::decode(provided.trim()).map_err(|_| SignatureError::Invalid)?;
    if !verify_with_any(secrets, oauth_message(params).as_bytes(), &expected) {
        return Err(SignatureError::Invalid);
    }
    check_timestamp(params, now, max_age_secs)
}

/// Signs OAuth query parameters. Used by the testing crate.
pub fn sign_oauth_query(secret: &Secret, params: &[(String, String)]) -> String {
    let mut m = mac(secret);
    m.update(oauth_message(params).as_bytes());
    hex::encode(m.finalize().into_bytes())
}

/// The message Shopify signs for app proxy requests.
pub fn proxy_message(params: &[(String, String)]) -> String {
    let mut grouped: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (key, value) in params {
        if key == "signature" {
            continue;
        }
        grouped.entry(key.clone()).or_default().push(value.clone());
    }
    let mut pairs: Vec<String> = grouped.into_iter().map(|(k, v)| format!("{k}={}", v.join(","))).collect();
    pairs.sort();
    pairs.concat()
}

/// Verifies an app proxy request's `signature` parameter, and that its signed
/// `timestamp` is within `max_age_secs` of `now`. A signed proxy URL can be replayed by
/// anyone who sees it, so the freshness check is on by default in ShopKit.
pub fn verify_app_proxy(
    secrets: &[&Secret],
    params: &[(String, String)],
    now: i64,
    max_age_secs: Option<i64>,
) -> Result<(), SignatureError> {
    let provided =
        params.iter().find(|(k, _)| k == "signature").map(|(_, v)| v.as_str()).ok_or(SignatureError::Missing)?;
    let expected = hex::decode(provided.trim()).map_err(|_| SignatureError::Invalid)?;
    if !verify_with_any(secrets, proxy_message(params).as_bytes(), &expected) {
        return Err(SignatureError::Invalid);
    }
    check_timestamp(params, now, max_age_secs)
}

/// Signs app proxy parameters. Used by the testing crate.
pub fn sign_app_proxy(secret: &Secret, params: &[(String, String)]) -> String {
    let mut m = mac(secret);
    m.update(proxy_message(params).as_bytes());
    hex::encode(m.finalize().into_bytes())
}

fn check_timestamp(params: &[(String, String)], now: i64, max_age_secs: Option<i64>) -> Result<(), SignatureError> {
    let Some(max_age) = max_age_secs else { return Ok(()) };
    let timestamp: i64 =
        params.iter().find(|(k, _)| k == "timestamp").and_then(|(_, v)| v.parse().ok()).ok_or(SignatureError::Stale)?;
    if (now - timestamp).abs() > max_age { Err(SignatureError::Stale) } else { Ok(()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect()
    }

    #[test]
    fn webhook_round_trip_and_raw_bytes() {
        let secret = Secret::new("hush");
        let body = br#"{"id":1,"name":"Order"}"#;
        let header = sign_webhook(&secret, body);
        assert!(verify_webhook(&[&secret], body, Some(&header)).is_ok());
        // Re-serialised JSON with the same meaning must fail: the HMAC covers raw bytes.
        let reformatted = br#"{"id": 1, "name": "Order"}"#;
        assert_eq!(verify_webhook(&[&secret], reformatted, Some(&header)), Err(SignatureError::Invalid));
        assert_eq!(verify_webhook(&[&secret], body, None), Err(SignatureError::Missing));
        assert_eq!(verify_webhook(&[&secret], body, Some("not base64!")), Err(SignatureError::Invalid));
    }

    /// Known-answer vector: the example on shopify.dev's "Authenticate app proxies" page.
    #[test]
    fn app_proxy_known_answer() {
        let secret = Secret::new("hush");
        let params = p(&[
            ("extra", "1"),
            ("extra", "2"),
            ("shop", "shop-name.myshopify.com"),
            ("logged_in_customer_id", "1"),
            ("path_prefix", "/apps/awesome_reviews"),
            ("timestamp", "1317327555"),
            ("signature", "4c68c8624d737112c91818c11017d24d334b524cb5c2b8ba08daa056f7395ddb"),
        ]);
        assert_eq!(
            proxy_message(&params),
            "extra=1,2logged_in_customer_id=1path_prefix=/apps/awesome_reviewsshop=shop-name.myshopify.comtimestamp=1317327555"
        );
        assert!(verify_app_proxy(&[&secret], &params, 1_317_327_555, Some(300)).is_ok());
        assert_eq!(verify_app_proxy(&[&secret], &params, 1_317_327_555 + 301, Some(300)), Err(SignatureError::Stale));
    }

    #[test]
    fn app_proxy_rejects_tampering() {
        let secret = Secret::new("hush");
        let mut params = p(&[("shop", "a.myshopify.com"), ("timestamp", "100")]);
        let sig = sign_app_proxy(&secret, &params);
        params.push(("signature".into(), sig));
        assert!(verify_app_proxy(&[&secret], &params, 100, Some(300)).is_ok());
        params[0].1 = "b.myshopify.com".into();
        assert_eq!(verify_app_proxy(&[&secret], &params, 100, Some(300)), Err(SignatureError::Invalid));
    }

    #[test]
    fn oauth_round_trip() {
        let secret = Secret::new("hush");
        let mut params = p(&[("shop", "a.myshopify.com"), ("code", "abc"), ("timestamp", "1000"), ("state", "x&y")]);
        assert_eq!(oauth_message(&params), "code=abc&shop=a.myshopify.com&state=x%26y&timestamp=1000");
        let sig = sign_oauth_query(&secret, &params);
        params.push(("hmac".into(), sig));
        assert!(verify_oauth_query(&[&secret], &params, 1000, Some(60)).is_ok());
        assert_eq!(verify_oauth_query(&[&secret], &params, 2000, Some(60)), Err(SignatureError::Stale));
        let other = Secret::new("other");
        assert_eq!(verify_oauth_query(&[&other], &params, 1000, None), Err(SignatureError::Invalid));
    }

    #[test]
    fn empty_values_are_signed_as_key_equals() {
        // Shopify signs `?foo=` as `foo=`; dropping the key would break the HMAC.
        let secret = Secret::new("hush");
        let mut params = p(&[("shop", "a.myshopify.com"), ("foo", ""), ("timestamp", "1000")]);
        assert_eq!(oauth_message(&params), "foo=&shop=a.myshopify.com&timestamp=1000");
        let sig = sign_oauth_query(&secret, &params);
        params.push(("hmac".into(), sig));
        assert!(verify_oauth_query(&[&secret], &params, 1000, Some(60)).is_ok());
        let proxy = p(&[("shop", "a.myshopify.com"), ("q", ""), ("timestamp", "1000")]);
        assert_eq!(proxy_message(&proxy), "q=shop=a.myshopify.comtimestamp=1000");
    }

    #[test]
    fn a_rotated_secret_still_verifies_during_the_rotation() {
        let (new, old) = (Secret::new("new"), Secret::new("old"));
        let mut params = p(&[("shop", "a.myshopify.com"), ("timestamp", "1000")]);
        let sig = sign_oauth_query(&old, &params);
        params.push(("hmac".into(), sig));
        assert!(verify_oauth_query(&[&new, &old], &params, 1000, None).is_ok());
        assert!(verify_oauth_query(&[&new], &params, 1000, None).is_err());
        let body = b"{}";
        assert!(verify_webhook(&[&new, &old], body, Some(&sign_webhook(&old, body))).is_ok());
    }

    #[test]
    fn oauth_array_params() {
        let params = p(&[("ids[]", "1"), ("ids[]", "2"), ("shop", "a.myshopify.com")]);
        assert_eq!(oauth_message(&params), r#"ids=["1", "2"]&shop=a.myshopify.com"#);
    }
}
