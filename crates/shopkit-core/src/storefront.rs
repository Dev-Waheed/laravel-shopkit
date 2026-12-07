//! The Storefront API: managing a shop's Storefront access tokens through the Admin API,
//! and a small client that queries the Storefront API with one.
//!
//! Creating tokens needs at least one `unauthenticated_*` scope (such as
//! `unauthenticated_read_product_listings`); the token gets the app's unauthenticated
//! scopes. A shop can have at most 100 tokens.
//!
//! Sources:
//! - <https://shopify.dev/docs/api/storefront> (endpoint, `X-Shopify-Storefront-Access-Token`)
//! - <https://shopify.dev/docs/api/admin-graphql/latest/mutations/storefrontAccessTokenCreate>
//! - <https://shopify.dev/docs/api/admin-graphql/latest/mutations/storefrontAccessTokenDelete>
//! - <https://shopify.dev/docs/api/admin-graphql/latest/objects/Shop> (`storefrontAccessTokens`)

use serde_json::{Value, json};

use crate::config::AppConfig;
use crate::graphql::{AdminClient, GraphqlError, GraphqlResponse};
use crate::secret::Secret;
use crate::shop::ShopDomain;

/// A Storefront access token, as the Admin API reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorefrontToken {
    /// The token's global ID, for [`delete_token`].
    pub id: String,
    /// The title it was created with.
    pub title: String,
    /// The token itself.
    pub access_token: Secret,
    /// The scopes it grants, such as `unauthenticated_read_product_listings`.
    pub access_scopes: Vec<String>,
    /// When it was created (ISO 8601).
    pub created_at: Option<String>,
}

const TOKEN_FIELDS: &str = "id title accessToken createdAt accessScopes { handle }";

fn parse_token(node: &Value) -> Option<StorefrontToken> {
    Some(StorefrontToken {
        id: node["id"].as_str()?.to_owned(),
        title: node["title"].as_str().unwrap_or_default().to_owned(),
        access_token: Secret::new(node["accessToken"].as_str()?),
        access_scopes: node["accessScopes"]
            .as_array()
            .map(|list| list.iter().filter_map(|s| s["handle"].as_str().map(str::to_owned)).collect())
            .unwrap_or_default(),
        created_at: node["createdAt"].as_str().map(str::to_owned),
    })
}

fn check(response: &GraphqlResponse, mutation: &str) -> Result<(), GraphqlError> {
    let errors = response.user_errors(mutation);
    if errors.is_empty() { Ok(()) } else { Err(GraphqlError::Errors(Value::Array(errors))) }
}

/// Creates a Storefront access token titled `title`.
pub async fn create_token(admin: &AdminClient, title: &str) -> Result<StorefrontToken, GraphqlError> {
    let mutation = format!(
        "mutation ShopKitStorefrontToken($input: StorefrontAccessTokenInput!) {{
  storefrontAccessTokenCreate(input: $input) {{ storefrontAccessToken {{ {TOKEN_FIELDS} }} userErrors {{ field message }} }}
}}"
    );
    let response = admin.graphql(mutation).variables(json!({ "input": { "title": title } })).send().await?;
    check(&response, "storefrontAccessTokenCreate")?;
    parse_token(&response.data["storefrontAccessTokenCreate"]["storefrontAccessToken"]).ok_or(GraphqlError::BadResponse)
}

/// The app's Storefront access tokens on the shop.
pub async fn list_tokens(admin: &AdminClient) -> Result<Vec<StorefrontToken>, GraphqlError> {
    let query = format!(
        "query ShopKitStorefrontTokens {{ shop {{ storefrontAccessTokens(first: 100) {{ nodes {{ {TOKEN_FIELDS} }} }} }} }}"
    );
    let response = admin.graphql(query).estimated_cost(5.0).send().await?;
    let nodes = response.data["shop"]["storefrontAccessTokens"]["nodes"].as_array().ok_or(GraphqlError::BadResponse)?;
    Ok(nodes.iter().filter_map(parse_token).collect())
}

/// The token titled `title`, created when the shop has none. Call it from install hooks
/// so a reinstall reuses the token instead of making another.
pub async fn ensure_token(admin: &AdminClient, title: &str) -> Result<StorefrontToken, GraphqlError> {
    if let Some(existing) = list_tokens(admin).await?.into_iter().find(|t| t.title == title) {
        return Ok(existing);
    }
    create_token(admin, title).await
}

/// Deletes a Storefront access token by its ID.
pub async fn delete_token(admin: &AdminClient, id: &str) -> Result<(), GraphqlError> {
    let mutation = r#"mutation ShopKitStorefrontTokenDelete($input: StorefrontAccessTokenDeleteInput!) {
  storefrontAccessTokenDelete(input: $input) { deletedStorefrontAccessTokenId userErrors { field message } }
}"#;
    let response = admin.graphql(mutation).variables(json!({ "input": { "id": id } })).send().await?;
    check(&response, "storefrontAccessTokenDelete")
}

/// A Storefront API client for one shop, authenticated with a public Storefront access
/// token. It never sends the Admin API token.
#[derive(Debug, Clone)]
pub struct StorefrontClient {
    shop: ShopDomain,
    token: Secret,
    http: reqwest::Client,
    base: url::Url,
    api_version: String,
    tag_shop: bool,
}

impl StorefrontClient {
    /// A client for `shop` with the API version from `config`.
    pub fn new(config: &AppConfig, shop: ShopDomain, token: Secret, http: reqwest::Client) -> Self {
        Self {
            base: config.shop_base(&shop),
            tag_shop: config.shop_base_override.is_some(),
            api_version: config.api_version.clone(),
            shop,
            token,
            http,
        }
    }

    /// A client for the same shop and settings as `admin`.
    pub fn for_admin(admin: &AdminClient, token: Secret) -> Self {
        Self::new(admin.manager().config(), admin.shop().clone(), token, admin.http().clone())
    }

    /// Uses another Storefront API version, such as `2027-01`.
    pub fn api_version(mut self, version: impl Into<String>) -> Self {
        self.api_version = version.into();
        self
    }

    /// The shop this client talks to.
    pub fn shop(&self) -> &ShopDomain {
        &self.shop
    }

    /// The GraphQL endpoint, `https://{shop}/api/{version}/graphql.json`.
    pub fn endpoint(&self) -> url::Url {
        let mut url = self.base.clone();
        url.set_path(&format!("/api/{}/graphql.json", self.api_version));
        url
    }

    /// Starts a query or mutation.
    pub fn graphql(&self, query: impl Into<String>) -> StorefrontRequest<'_> {
        StorefrontRequest { client: self, query: query.into(), variables: Value::Null }
    }
}

/// A Storefront API request being built.
#[derive(Debug)]
pub struct StorefrontRequest<'a> {
    client: &'a StorefrontClient,
    query: String,
    variables: Value,
}

impl StorefrontRequest<'_> {
    /// Sets the variables.
    pub fn variables(mut self, variables: Value) -> Self {
        self.variables = variables;
        self
    }

    /// Sends the request. No retries: `401` is [`GraphqlError::Unauthorized`], `403`
    /// [`GraphqlError::Forbidden`], and `429` or `430` (Shopify's bot protection)
    /// [`GraphqlError::Throttled`].
    pub async fn send(self) -> Result<GraphqlResponse, GraphqlError> {
        let client = self.client;
        let mut body = json!({ "query": self.query });
        if !self.variables.is_null() {
            body["variables"] = self.variables;
        }
        let mut request = client
            .http
            .post(client.endpoint())
            .header("X-Shopify-Storefront-Access-Token", client.token.expose())
            .json(&body);
        if client.tag_shop {
            request = request.header("x-shopkit-shop", client.shop.as_str());
        }
        let response = request.send().await.map_err(|e| GraphqlError::Transport(e.without_url().to_string()))?;
        match response.status().as_u16() {
            401 => return Err(GraphqlError::Unauthorized),
            403 => return Err(GraphqlError::Forbidden),
            429 | 430 => return Err(GraphqlError::Throttled),
            s if !(200..300).contains(&s) => return Err(GraphqlError::Http(s)),
            _ => {}
        }
        let raw: Value = response.json().await.map_err(|_| GraphqlError::BadResponse)?;
        if let Some(errors) = raw.get("errors").filter(|e| !e.is_null()) {
            return Err(GraphqlError::Errors(errors.clone()));
        }
        Ok(GraphqlResponse {
            data: raw.get("data").cloned().unwrap_or(Value::Null),
            extensions: raw.get("extensions").cloned().unwrap_or(Value::Null),
        })
    }
}
