//! Session tokens (also called ID tokens) that App Bridge sends with every request from
//! an embedded app.
//!
//! Source: <https://shopify.dev/docs/apps/build/authentication-authorization/session-tokens>.
//! A session token is a JWT signed with HS256 using the app's client secret. It is valid
//! only when the signature matches, `exp` is in the future, `nbf` is in the past, `aud`
//! is the app's client ID, and the hosts of `iss` and `dest` match. The shop is the
//! host of `dest`.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{Hmac, KeyInit, Mac};
use serde::Deserialize;
use sha2::Sha256;

use crate::secret::Secret;
use crate::shop::ShopDomain;

/// The verified contents of a session token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionClaims {
    /// The shop, taken from the host of `dest`. This is the only trustworthy source of
    /// the shop for a request.
    pub shop: ShopDomain,
    /// The staff member's user ID (`sub`), when the token has one.
    pub user_id: Option<String>,
    /// The admin session ID (`sid`), when present.
    pub session_id: Option<String>,
    /// The token's unique ID (`jti`).
    pub token_id: Option<String>,
    /// Expiry, in Unix seconds.
    pub expires_at: i64,
    /// Issued-at, in Unix seconds.
    pub issued_at: Option<i64>,
}

/// Why a session token was rejected. The message never includes the token.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum JwtReason {
    /// The token is not three base64url segments.
    #[error("session token is malformed")]
    Malformed,
    /// The header names an algorithm other than HS256 (including `none`).
    #[error("session token uses an unsupported algorithm")]
    UnsupportedAlgorithm,
    /// The signature does not match the app's client secret.
    #[error("session token signature is invalid")]
    BadSignature,
    /// `exp` has passed.
    #[error("session token has expired")]
    Expired,
    /// `nbf` is in the future.
    #[error("session token is not valid yet")]
    NotYetValid,
    /// `aud` is not this app's client ID.
    #[error("session token was issued for another app")]
    WrongAudience,
    /// `iss` and `dest` name different hosts, or `dest` is not a shop.
    #[error("session token issuer and destination do not match")]
    IssuerMismatch,
}

#[derive(Deserialize)]
struct Header {
    alg: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Audience {
    One(String),
    Many(Vec<String>),
}

#[derive(Deserialize)]
struct RawClaims {
    iss: Option<String>,
    dest: String,
    aud: Audience,
    sub: Option<String>,
    exp: i64,
    nbf: Option<i64>,
    iat: Option<i64>,
    jti: Option<String>,
    sid: Option<String>,
}

/// Checks session tokens for one app.
#[derive(Debug, Clone)]
pub struct SessionTokenVerifier {
    client_id: String,
    secrets: Vec<Secret>,
    leeway_secs: i64,
}

impl SessionTokenVerifier {
    /// A verifier for the app with this client ID (API key) and client secret.
    /// The clock leeway defaults to 5 seconds.
    pub fn new(client_id: impl Into<String>, client_secret: Secret) -> Self {
        Self { client_id: client_id.into(), secrets: vec![client_secret], leeway_secs: 5 }
    }

    /// Also accepts tokens signed with a previous client secret, while a rotated secret
    /// is still in use.
    pub fn with_previous_secret(mut self, secret: Secret) -> Self {
        if !secret.is_empty() {
            self.secrets.push(secret);
        }
        self
    }

    /// Sets the clock leeway in seconds, clamped to 0–10.
    pub fn with_leeway(mut self, seconds: i64) -> Self {
        self.leeway_secs = seconds.clamp(0, 10);
        self
    }

    /// Verifies an admin session token (App Bridge, admin UI extensions) at time `now`
    /// (Unix seconds). `iss` and `dest` must be `https://` URLs on the same shop.
    pub fn verify(&self, token: &str, now: i64) -> Result<SessionClaims, JwtReason> {
        let claims = self.verify_signed(token, now)?;
        let dest_host = https_host(&claims.dest).ok_or(JwtReason::IssuerMismatch)?;
        let iss_host = claims.iss.as_deref().and_then(https_host).ok_or(JwtReason::IssuerMismatch)?;
        if dest_host != iss_host {
            return Err(JwtReason::IssuerMismatch);
        }
        let shop = ShopDomain::parse(&dest_host).map_err(|_| JwtReason::IssuerMismatch)?;
        Ok(SessionClaims {
            shop,
            user_id: claims.sub.filter(|s| !s.is_empty()),
            session_id: claims.sid,
            token_id: claims.jti,
            expires_at: claims.exp,
            issued_at: claims.iat,
        })
    }

    /// Verifies a token from a UI extension.
    ///
    /// - Checkout and customer account tokens carry the shop as a bare host in `dest`
    ///   (`store.myshopify.com`), no `iss`, and the customer's GID in `sub` when a customer
    ///   is logged in and the app may read customers.
    /// - POS tokens (`shopify.session.getSessionToken()`) and admin UI extension tokens are
    ///   Shopify OpenID Connect ID tokens: `iss` and `dest` are `https://` shop URLs and
    ///   `sub` is the authenticated user's ID (for POS, the logged-in account, not the
    ///   pinned staff member).
    ///
    /// Both kinds pass; [`ExtensionClaims::staff_token`] tells them apart.
    ///
    /// Source: <https://shopify.dev/docs/api/checkout-ui-extensions/latest/target-apis/platform-apis/session-token-api>
    pub fn verify_extension(&self, token: &str, now: i64) -> Result<ExtensionClaims, JwtReason> {
        let claims = self.verify_signed(token, now)?;
        let dest_host = https_host(&claims.dest)
            .or_else(|| ShopDomain::parse(&claims.dest).ok().map(|s| s.as_str().to_owned()))
            .ok_or(JwtReason::IssuerMismatch)?;
        if let Some(iss) = &claims.iss
            && https_host(iss).as_deref() != Some(dest_host.as_str())
        {
            return Err(JwtReason::IssuerMismatch);
        }
        let shop = ShopDomain::parse(&dest_host).map_err(|_| JwtReason::IssuerMismatch)?;
        let sub = claims.sub.filter(|s| !s.is_empty());
        let customer_id = sub.clone().filter(|s| s.starts_with("gid://shopify/Customer/"));
        let user_id = sub.filter(|s| !s.starts_with("gid://"));
        let staff_token = claims.iss.is_some();
        Ok(ExtensionClaims { shop, customer_id, user_id, token_id: claims.jti, expires_at: claims.exp, staff_token })
    }

    fn verify_signed(&self, token: &str, now: i64) -> Result<RawClaims, JwtReason> {
        let mut parts = token.split('.');
        let (Some(header_b64), Some(payload_b64), Some(signature_b64), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(JwtReason::Malformed);
        };

        // Check the algorithm before anything else, so `alg: none` and asymmetric
        // algorithms are refused without looking at the signature.
        let header_bytes = URL_SAFE_NO_PAD.decode(header_b64).map_err(|_| JwtReason::Malformed)?;
        let header: Header = serde_json::from_slice(&header_bytes).map_err(|_| JwtReason::Malformed)?;
        if header.alg != "HS256" {
            return Err(JwtReason::UnsupportedAlgorithm);
        }

        let signature = URL_SAFE_NO_PAD.decode(signature_b64).map_err(|_| JwtReason::Malformed)?;
        let signed = &token.as_bytes()[..header_b64.len() + 1 + payload_b64.len()];
        let signature_ok = self.secrets.iter().any(|secret| {
            let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(secret.expose().as_bytes()) else {
                return false;
            };
            mac.update(signed);
            mac.verify_slice(&signature).is_ok()
        });
        if !signature_ok {
            return Err(JwtReason::BadSignature);
        }

        let payload = URL_SAFE_NO_PAD.decode(payload_b64).map_err(|_| JwtReason::Malformed)?;
        let claims: RawClaims = serde_json::from_slice(&payload).map_err(|_| JwtReason::Malformed)?;

        if claims.exp <= now - self.leeway_secs {
            return Err(JwtReason::Expired);
        }
        if claims.nbf.is_some_and(|nbf| nbf > now + self.leeway_secs) {
            return Err(JwtReason::NotYetValid);
        }
        let audience_ok = match &claims.aud {
            Audience::One(aud) => aud == &self.client_id,
            Audience::Many(auds) => auds.iter().any(|aud| aud == &self.client_id),
        };
        if !audience_ok {
            return Err(JwtReason::WrongAudience);
        }

        Ok(claims)
    }
}

/// The verified contents of an extension session token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtensionClaims {
    /// The shop, from `dest`.
    pub shop: ShopDomain,
    /// The logged-in customer's GID (`gid://shopify/Customer/…`), when present.
    pub customer_id: Option<String>,
    /// The staff member's ID, for tokens from admin contexts.
    pub user_id: Option<String>,
    /// The token's unique ID (`jti`), usable as a replay nonce.
    pub token_id: Option<String>,
    /// Expiry, in Unix seconds.
    pub expires_at: i64,
    /// True for ID tokens issued to a staff user (admin UI extensions, POS), which carry
    /// `iss`; false for checkout and customer account tokens.
    pub staff_token: bool,
}

/// Reads the shop from a token's `dest` claim **without verifying it**. Only use this to
/// choose which app's credentials to verify the token with.
pub fn peek_shop(token: &str) -> Option<ShopDomain> {
    let payload = token.split('.').nth(1)?;
    let bytes = URL_SAFE_NO_PAD.decode(payload).ok()?;
    let value: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let dest = value.get("dest")?.as_str()?;
    https_host(dest).and_then(|h| ShopDomain::parse(&h).ok()).or_else(|| ShopDomain::parse(dest).ok())
}

/// The lowercase host of an `https://` URL with no credentials or port.
fn https_host(value: &str) -> Option<String> {
    let url = url::Url::parse(value).ok()?;
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() || url.port().is_some() {
        return None;
    }
    url.host_str().map(str::to_ascii_lowercase)
}

/// Encodes and signs claims as an HS256 JWT. Used by tests and the testing crate.
#[doc(hidden)]
pub fn sign_hs256(claims: &serde_json::Value, secret: &str) -> String {
    let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"HS256","typ":"JWT"}"#);
    let payload = URL_SAFE_NO_PAD.encode(claims.to_string());
    let signing_input = format!("{header}.{payload}");
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("HMAC accepts any key length");
    mac.update(signing_input.as_bytes());
    let signature = URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
    format!("{signing_input}.{signature}")
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use serde_json::json;

    use super::*;

    const NOW: i64 = 1_800_000_000;

    fn claims(shop: &str) -> serde_json::Value {
        json!({
            "iss": format!("https://{shop}/admin"),
            "dest": format!("https://{shop}"),
            "aud": "client-id",
            "sub": "42",
            "exp": NOW + 60,
            "nbf": NOW - 5,
            "iat": NOW - 5,
            "jti": "jti-1",
            "sid": "sid-1",
        })
    }

    fn verifier() -> SessionTokenVerifier {
        SessionTokenVerifier::new("client-id", Secret::new("secret"))
    }

    #[test]
    fn accepts_a_valid_token() {
        let token = sign_hs256(&claims("cool.myshopify.com"), "secret");
        let verified = verifier().verify(&token, NOW).unwrap();
        assert_eq!(verified.shop.as_str(), "cool.myshopify.com");
        assert_eq!(verified.user_id.as_deref(), Some("42"));
    }

    #[test]
    fn accepts_a_previous_secret() {
        let token = sign_hs256(&claims("cool.myshopify.com"), "old");
        assert_eq!(verifier().verify(&token, NOW), Err(JwtReason::BadSignature));
        let rotated = verifier().with_previous_secret(Secret::new("old"));
        assert!(rotated.verify(&token, NOW).is_ok());
    }

    #[test]
    fn rejects_bad_tokens() {
        let v = verifier();
        let good = claims("cool.myshopify.com");

        assert_eq!(v.verify("abc", NOW), Err(JwtReason::Malformed));
        assert_eq!(v.verify(&sign_hs256(&good, "wrong"), NOW), Err(JwtReason::BadSignature));

        let mut expired = good.clone();
        expired["exp"] = json!(NOW - 10);
        assert_eq!(v.verify(&sign_hs256(&expired, "secret"), NOW), Err(JwtReason::Expired));

        let mut future = good.clone();
        future["nbf"] = json!(NOW + 60);
        assert_eq!(v.verify(&sign_hs256(&future, "secret"), NOW), Err(JwtReason::NotYetValid));

        let mut other_app = good.clone();
        other_app["aud"] = json!("someone-else");
        assert_eq!(v.verify(&sign_hs256(&other_app, "secret"), NOW), Err(JwtReason::WrongAudience));

        let mut mismatch = good.clone();
        mismatch["iss"] = json!("https://other.myshopify.com/admin");
        assert_eq!(v.verify(&sign_hs256(&mismatch, "secret"), NOW), Err(JwtReason::IssuerMismatch));

        let mut not_a_shop = good.clone();
        not_a_shop["iss"] = json!("https://evil.com/admin");
        not_a_shop["dest"] = json!("https://evil.com");
        assert_eq!(v.verify(&sign_hs256(&not_a_shop, "secret"), NOW), Err(JwtReason::IssuerMismatch));
    }

    #[test]
    fn rejects_alg_none_and_other_algorithms() {
        let payload = URL_SAFE_NO_PAD.encode(claims("cool.myshopify.com").to_string());
        for alg in ["none", "RS256", "HS512", "hs256"] {
            let header = URL_SAFE_NO_PAD.encode(format!(r#"{{"alg":"{alg}","typ":"JWT"}}"#));
            let token = format!("{header}.{payload}.");
            assert_eq!(verifier().verify(&token, NOW), Err(JwtReason::UnsupportedAlgorithm), "{alg}");
        }
    }

    #[test]
    fn extension_tokens_use_a_bare_dest() {
        let claims = json!({
            "dest": "cool.myshopify.com",
            "aud": "client-id",
            "sub": "gid://shopify/Customer/7",
            "exp": NOW + 300,
            "nbf": NOW,
            "iat": NOW,
            "jti": "nonce",
        });
        let token = sign_hs256(&claims, "secret");
        let verified = verifier().verify_extension(&token, NOW).unwrap();
        assert_eq!(verified.shop.as_str(), "cool.myshopify.com");
        assert_eq!(verified.customer_id.as_deref(), Some("gid://shopify/Customer/7"));
        // Not an admin token: no iss.
        assert_eq!(verifier().verify(&token, NOW), Err(JwtReason::IssuerMismatch));
        assert!(!verified.staff_token);
        // Admin and POS ID tokens also pass the extension check, as staff tokens.
        let admin = sign_hs256(&super::tests::claims("cool.myshopify.com"), "secret");
        let staff = verifier().verify_extension(&admin, NOW).unwrap();
        assert_eq!(staff.user_id.as_deref(), Some("42"));
        assert!(staff.staff_token);
        // Bad dest and wrong secret are refused.
        let mut bad = claims.clone();
        bad["dest"] = json!("evil.com");
        assert_eq!(verifier().verify_extension(&sign_hs256(&bad, "secret"), NOW), Err(JwtReason::IssuerMismatch));
        assert_eq!(verifier().verify_extension(&sign_hs256(&claims, "nope"), NOW), Err(JwtReason::BadSignature));
        assert_eq!(peek_shop(&token).unwrap().as_str(), "cool.myshopify.com");
    }

    #[test]
    fn leeway_is_clamped() {
        let mut just_expired = claims("cool.myshopify.com");
        just_expired["exp"] = json!(NOW - 3);
        let token = sign_hs256(&just_expired, "secret");
        assert!(verifier().verify(&token, NOW).is_ok());
        assert_eq!(verifier().with_leeway(0).verify(&token, NOW), Err(JwtReason::Expired));
        let mut long_expired = claims("cool.myshopify.com");
        long_expired["exp"] = json!(NOW - 15);
        let token = sign_hs256(&long_expired, "secret");
        assert_eq!(verifier().with_leeway(1_000).verify(&token, NOW), Err(JwtReason::Expired));
    }
}
