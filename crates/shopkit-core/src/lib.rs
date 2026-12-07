//! # ShopKit core
//!
//! Framework-agnostic building blocks for apps that run inside the Shopify admin:
//!
//! - [`session_token`]: verify the session tokens App Bridge sends.
//! - [`oauth`] and [`manager`]: token exchange, expiring offline tokens and
//!   single-flight refresh.
//! - [`signatures`]: webhook, OAuth and app proxy HMAC checks.
//! - [`webhooks`]: verified, deduplicated deliveries.
//! - [`graphql`]: a cost-aware GraphQL Admin API client.
//! - [`rest`]: the legacy REST Admin API, with rate limiting, pagination and resource helpers.
//! - [`extensions`]: app embeds and blocks, web pixels, Flow actions and triggers, Functions.
//! - [`billing`]: plan checks for Shopify App Pricing, and legacy Billing API flows.
//! - [`storefront`], [`scopes`], [`metafields`]: Storefront API tokens and client, granted
//!   and optional scopes, metafields and metaobjects.
//!
//! The shop is always a [`ShopDomain`] that ShopKit established itself (from a
//! verified session token, a verified webhook or a stored install), never a raw string
//! from the request.
//!
//! ShopKit is an independent project, not affiliated with Shopify Inc. or Laravel.
//! It is written from Shopify's public documentation; see `CLEANROOM.md`.

pub mod app_only;
pub mod billing;
pub mod bulk;
pub mod clock;
pub mod config;
pub mod extensions;
pub mod graphql;
pub mod manager;
pub mod metafields;
pub mod oauth;
pub mod redirect;
pub mod rest;
pub mod scopes;
pub mod secret;
pub mod session_token;
pub mod shop;
pub mod signatures;
pub mod storefront;
pub mod tokens;
pub mod webhooks;

pub use config::{AppConfig, AppCredentials};
pub use graphql::{AdminClient, GraphqlError, GraphqlResponse, Paginated, Throttle};
pub use manager::{Installed, TokenError, TokenManager};
pub use rest::{Rest, RestError, RestResponse};
pub use secret::Secret;
pub use session_token::{ExtensionClaims, JwtReason, SessionClaims, SessionTokenVerifier};
pub use shop::ShopDomain;
pub use tokens::{OfflineToken, OnlineToken, TokenStore};
