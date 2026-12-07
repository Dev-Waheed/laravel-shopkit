//! Application-only access tokens: Admin API tokens for an installed store, without a
//! merchant session and without a refresh token.
//!
//! The app signs a short-lived JWT (a *client assertion*) with its own private key and
//! posts it to the store's token endpoint (`grant_type=client_credentials`). Shopify
//! answers with an access token that lasts about an hour. Getting a new one does not
//! revoke the current one, so renewal is safe from any number of servers.
//!
//! ShopKit uses them as a fallback: when a shop's offline token can no longer be used
//! (its refresh token expired or was lost, or a legacy token was revoked by a failed
//! migration) the shop keeps working instead of waiting for the merchant to open the
//! app. Register the public key ([`AppKey::public_jwk`]) in the Dev Dashboard under
//! Settings → Credentials → Public keys.
//!
//! Source: <https://shopify.dev/docs/apps/build/authentication-authorization/application-only-access-tokens>

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use p256::ecdsa::signature::Signer;
use p256::ecdsa::{Signature, SigningKey};
use p256::pkcs8::{DecodePrivateKey, EncodePrivateKey, LineEnding};
use serde_json::{Value, json};

use crate::shop::ShopDomain;

/// `client_assertion_type` for a signed JWT.
pub const CLIENT_ASSERTION_TYPE: &str = "urn:ietf:params:oauth:client-assertion-type:jwt-bearer";

/// How long a client assertion is valid. Shopify allows at most 300 seconds.
pub const ASSERTION_LIFETIME_SECS: i64 = 60;

/// Why an app key could not be loaded.
#[derive(Debug, thiserror::Error)]
pub enum AppKeyError {
    /// The PEM is not a P-256 private key.
    #[error("the app key is not a P-256 (ES256) private key in PEM form")]
    InvalidKey,
    /// The key ID is empty.
    #[error("the app key needs the key ID (kid) registered in the Dev Dashboard")]
    MissingKeyId,
    /// The system random number generator failed.
    #[error("could not read random bytes")]
    Random,
}

/// The app's private signing key (ES256, P-256) and the key ID it was registered under.
#[derive(Clone)]
pub struct AppKey {
    kid: String,
    signing: SigningKey,
}

impl std::fmt::Debug for AppKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppKey").field("kid", &self.kid).field("signing", &"[redacted]").finish()
    }
}

impl AppKey {
    /// Loads a PEM private key (`BEGIN PRIVATE KEY`, or OpenSSL's `BEGIN EC PRIVATE KEY`).
    pub fn from_pem(kid: &str, pem: &str) -> Result<Self, AppKeyError> {
        if kid.trim().is_empty() {
            return Err(AppKeyError::MissingKeyId);
        }
        let pem = pem.trim();
        let signing = SigningKey::from_pkcs8_pem(pem)
            .ok()
            .or_else(|| p256::SecretKey::from_sec1_pem(pem).ok().map(SigningKey::from))
            .ok_or(AppKeyError::InvalidKey)?;
        Ok(Self { kid: kid.trim().to_owned(), signing })
    }

    /// A new random key. Save [`to_pem`](Self::to_pem) somewhere safe and register
    /// [`public_jwk`](Self::public_jwk) in the Dev Dashboard.
    pub fn generate(kid: &str) -> Result<Self, AppKeyError> {
        if kid.trim().is_empty() {
            return Err(AppKeyError::MissingKeyId);
        }
        for _ in 0..8 {
            let mut bytes = [0u8; 32];
            getrandom::fill(&mut bytes).map_err(|_| AppKeyError::Random)?;
            if let Ok(signing) = SigningKey::from_slice(&bytes) {
                return Ok(Self { kid: kid.trim().to_owned(), signing });
            }
        }
        Err(AppKeyError::Random)
    }

    /// The key ID.
    pub fn kid(&self) -> &str {
        &self.kid
    }

    /// The private key as PKCS#8 PEM. Keep it secret.
    pub fn to_pem(&self) -> String {
        self.signing.to_pkcs8_pem(LineEnding::LF).map(|pem| pem.to_string()).unwrap_or_default()
    }

    /// The public key as a JWK, ready to paste into the Dev Dashboard.
    pub fn public_jwk(&self) -> Value {
        let point = self.signing.verifying_key().to_sec1_point(false);
        let x = point.x().map(|x| URL_SAFE_NO_PAD.encode(x)).unwrap_or_default();
        let y = point.y().map(|y| URL_SAFE_NO_PAD.encode(y)).unwrap_or_default();
        json!({ "kty": "EC", "crv": "P-256", "x": x, "y": y, "kid": self.kid, "alg": "ES256", "use": "sig" })
    }

    /// A fresh client assertion for `shop`, valid for [`ASSERTION_LIFETIME_SECS`].
    /// Shopify accepts each one once, so sign a new one for every request and retry.
    pub fn client_assertion(&self, client_id: &str, shop: &ShopDomain, now: i64) -> Result<String, AppKeyError> {
        let mut jti = [0u8; 16];
        getrandom::fill(&mut jti).map_err(|_| AppKeyError::Random)?;
        let header = json!({ "alg": "ES256", "typ": "JWT", "kid": self.kid });
        let claims = json!({
            "iss": client_id,
            "sub": client_id,
            "aud": format!("https://{}/admin/oauth/access_token", shop.as_str()),
            "iat": now,
            "exp": now + ASSERTION_LIFETIME_SECS,
            "jti": hex::encode(jti),
        });
        let signing_input =
            format!("{}.{}", URL_SAFE_NO_PAD.encode(header.to_string()), URL_SAFE_NO_PAD.encode(claims.to_string()));
        let signature: Signature = self.signing.sign(signing_input.as_bytes());
        Ok(format!("{signing_input}.{}", URL_SAFE_NO_PAD.encode(signature.to_bytes())))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use p256::ecdsa::VerifyingKey;
    use p256::ecdsa::signature::Verifier;

    #[test]
    fn keys_round_trip_and_assertions_verify() {
        let key = AppKey::generate("key-1").unwrap();
        let loaded = AppKey::from_pem("key-1", &key.to_pem()).unwrap();
        assert_eq!(loaded.public_jwk(), key.public_jwk());
        let jwk = key.public_jwk();
        assert_eq!(jwk["kty"], "EC");
        assert!(jwk.get("d").is_none(), "no private parts in the JWK");

        let shop = ShopDomain::parse("cool.myshopify.com").unwrap();
        let jwt = key.client_assertion("client-id", &shop, 1_000).unwrap();
        let parts: Vec<&str> = jwt.split('.').collect();
        assert_eq!(parts.len(), 3);
        let claims: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[1]).unwrap()).unwrap();
        assert_eq!(claims["aud"], "https://cool.myshopify.com/admin/oauth/access_token");
        assert_eq!(claims["exp"], 1_060);
        let header: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[0]).unwrap()).unwrap();
        assert_eq!(header["kid"], "key-1");

        let signature = Signature::from_slice(&URL_SAFE_NO_PAD.decode(parts[2]).unwrap()).unwrap();
        let verifying: &VerifyingKey = key.signing.verifying_key();
        verifying.verify(format!("{}.{}", parts[0], parts[1]).as_bytes(), &signature).unwrap();

        let again = key.client_assertion("client-id", &shop, 1_000).unwrap();
        assert_ne!(jwt, again, "every assertion has its own jti");
        assert!(AppKey::from_pem("", &key.to_pem()).is_err());
        assert!(AppKey::from_pem("k", "not a key").is_err());
    }
}
