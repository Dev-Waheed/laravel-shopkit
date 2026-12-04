//! Validated shop domains.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A store's permanent `*.myshopify.com` domain, such as `cool-shop.myshopify.com`.
///
/// The only way to build one is through [`ShopDomain::parse`], which rejects anything
/// that is not a lowercase `<handle>.myshopify.com` host. Code that needs a shop takes a
/// `ShopDomain`, never a raw string, so unchecked request input cannot reach token
/// lookups or API calls.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ShopDomain(String);

/// Why a value is not a valid shop domain.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("`{0}` is not a valid *.myshopify.com shop domain")]
pub struct InvalidShopDomain(pub String);

const SUFFIX: &str = ".myshopify.com";

impl ShopDomain {
    /// Parses a shop domain.
    ///
    /// Accepts `handle.myshopify.com`, optionally with an `https://` prefix and a trailing
    /// slash, case-insensitively. The handle must be 1–60 characters of `a-z`, `0-9` and
    /// `-`, and may not start or end with `-`.
    pub fn parse(input: &str) -> Result<Self, InvalidShopDomain> {
        let invalid = || InvalidShopDomain(input.chars().take(100).collect());
        let mut value = input.trim().to_ascii_lowercase();
        if let Some(rest) = value.strip_prefix("https://") {
            value = rest.to_owned();
        }
        if let Some(rest) = value.strip_suffix('/') {
            value = rest.to_owned();
        }
        let handle = value.strip_suffix(SUFFIX).ok_or_else(invalid)?;
        let valid_handle = !handle.is_empty()
            && handle.len() <= 60
            && !handle.starts_with('-')
            && !handle.ends_with('-')
            && handle.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
        if !valid_handle {
            return Err(invalid());
        }
        Ok(Self(value))
    }

    /// Leniently reads a shop from configuration: `cool-shop`, `cool-shop.myshopify.com`,
    /// `https://cool-shop.myshopify.com/admin` or `https://admin.shopify.com/store/cool-shop`.
    /// Use it for values you typed yourself, never for request input.
    pub fn normalize(input: &str) -> Result<Self, InvalidShopDomain> {
        let value = input.trim().trim_end_matches('/').to_ascii_lowercase();
        let value = value.strip_prefix("https://").or_else(|| value.strip_prefix("http://")).unwrap_or(&value);
        if let Some(rest) = value.strip_prefix("admin.shopify.com/store/") {
            let handle = rest.split('/').next().unwrap_or_default();
            return Self::parse(&format!("{handle}{SUFFIX}")).map_err(|_| InvalidShopDomain(input.to_owned()));
        }
        let host = value.split('/').next().unwrap_or_default();
        let candidate = if host.contains('.') { host.to_owned() } else { format!("{host}{SUFFIX}") };
        Self::parse(&candidate).map_err(|_| InvalidShopDomain(input.to_owned()))
    }

    /// The full domain, such as `cool-shop.myshopify.com`.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The store handle, such as `cool-shop`.
    pub fn handle(&self) -> &str {
        &self.0[..self.0.len() - SUFFIX.len()]
    }

    /// `https://cool-shop.myshopify.com`.
    pub fn origin(&self) -> String {
        format!("https://{}", self.0)
    }
}

impl fmt::Debug for ShopDomain {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ShopDomain({})", self.0)
    }
}

impl fmt::Display for ShopDomain {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for ShopDomain {
    type Err = InvalidShopDomain;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

impl Serialize for ShopDomain {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for ShopDomain {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn accepts_valid_domains() {
        for input in [
            "cool-shop.myshopify.com",
            "COOL-SHOP.myshopify.com",
            "https://cool-shop.myshopify.com/",
            "a1.myshopify.com",
        ] {
            assert!(ShopDomain::parse(input).is_ok(), "{input}");
        }
        let shop = ShopDomain::parse("https://Cool-Shop.myshopify.com").unwrap();
        assert_eq!(shop.as_str(), "cool-shop.myshopify.com");
        assert_eq!(shop.handle(), "cool-shop");
        assert_eq!(shop.origin(), "https://cool-shop.myshopify.com");
    }

    #[test]
    fn normalizes_configuration_values() {
        for input in [
            "cool-shop",
            "cool-shop.myshopify.com",
            "https://cool-shop.myshopify.com/admin",
            "https://admin.shopify.com/store/cool-shop",
            "https://admin.shopify.com/store/cool-shop/apps/x",
        ] {
            assert_eq!(ShopDomain::normalize(input).unwrap().as_str(), "cool-shop.myshopify.com", "{input}");
        }
        assert!(ShopDomain::normalize("evil.com").is_err());
    }

    #[test]
    fn rejects_lookalikes() {
        for input in [
            "",
            "cool-shop",
            "cool-shop.myshopify.com.evil.com",
            "evil.com/cool-shop.myshopify.com",
            "cool_shop.myshopify.com",
            "cool.shop.myshopify.com",
            "-cool.myshopify.com",
            "cool-.myshopify.com",
            ".myshopify.com",
            "cool-shop.myshopify.com:443",
            "http://cool-shop.myshopify.com",
            "cool-shop.myshopify.co",
            "user@cool-shop.myshopify.com",
        ] {
            assert!(ShopDomain::parse(input).is_err(), "{input}");
        }
    }
}
