//! Granted and optional access scopes.
//!
//! The app's required scopes (`scopes` in `shopify.app.toml`) are granted on install.
//! Optional scopes (`optional_scopes`) are asked for at run time from the embedded app
//! with App Bridge, which is client-side JavaScript:
//!
//! ```js
//! const { result } = await shopify.scopes.request(["read_discounts"]);
//! // result is "granted-all" or "declined-all"
//! ```
//!
//! The server reads what the shop granted with [`granted`] or [`missing`], and gives
//! optional scopes back with [`revoke`]. Shopify also sends the `app/scopes_update`
//! webhook when the granted scopes change.
//!
//! Sources:
//! - <https://shopify.dev/docs/apps/build/authentication-authorization/app-installation/manage-access-scopes>
//! - <https://shopify.dev/docs/api/app-home/apis/authentication-and-data/scopes-api>
//! - <https://shopify.dev/docs/api/admin-graphql/latest/objects/AppInstallation> (`accessScopes`)
//! - <https://shopify.dev/docs/api/admin-graphql/latest/mutations/appRevokeAccessScopes>

use serde_json::{Value, json};

use crate::graphql::{AdminClient, GraphqlError};

/// The scopes the shop granted the app, as handles such as `write_products`.
pub async fn granted(admin: &AdminClient) -> Result<Vec<String>, GraphqlError> {
    let response = admin
        .graphql("query ShopKitAccessScopes { currentAppInstallation { accessScopes { handle } } }")
        .estimated_cost(2.0)
        .send()
        .await?;
    let list = response.data["currentAppInstallation"]["accessScopes"].as_array().ok_or(GraphqlError::BadResponse)?;
    Ok(list.iter().filter_map(|s| s["handle"].as_str().map(str::to_owned)).collect())
}

/// The scopes in `required` that the shop has not granted. Pass your configured scopes,
/// for example `scopes::split(&settings.scopes)`.
pub async fn missing(admin: &AdminClient, required: &[&str]) -> Result<Vec<String>, GraphqlError> {
    Ok(missing_from(&granted(admin).await?, required))
}

/// The scopes in `required` not covered by `granted`. Comparison ignores case and
/// spaces, and a `write_` scope covers the matching `read_` scope (Shopify grants read
/// with write). Each missing scope appears once, in the order of `required`.
pub fn missing_from(granted: &[String], required: &[&str]) -> Vec<String> {
    let granted: Vec<String> = granted.iter().map(|s| s.trim().to_ascii_lowercase()).collect();
    let mut missing: Vec<String> = Vec::new();
    for scope in required.iter().map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty()) {
        let implied_by = scope.replacen("read_", "write_", 1);
        let covered = granted.iter().any(|g| *g == scope || (implied_by != scope && *g == implied_by));
        if !covered && !missing.contains(&scope) {
            missing.push(scope);
        }
    }
    missing
}

/// Splits a comma-separated scope list, such as the `scopes` setting.
pub fn split(list: &str) -> Vec<&str> {
    list.split(',').map(str::trim).filter(|s| !s.is_empty()).collect()
}

/// Gives back optional scopes the app no longer needs. Shopify refuses to revoke
/// required scopes; its `userErrors` come back as [`GraphqlError::Errors`]. Returns the
/// revoked handles.
pub async fn revoke(admin: &AdminClient, scopes: &[&str]) -> Result<Vec<String>, GraphqlError> {
    if scopes.is_empty() {
        return Ok(Vec::new());
    }
    let mutation = r#"mutation ShopKitRevokeScopes($scopes: [String!]!) {
  appRevokeAccessScopes(scopes: $scopes) { revoked { handle } userErrors { field message code } }
}"#;
    let response = admin.graphql(mutation).variables(json!({ "scopes": scopes })).send().await?;
    let errors = response.user_errors("appRevokeAccessScopes");
    if !errors.is_empty() {
        return Err(GraphqlError::Errors(Value::Array(errors)));
    }
    Ok(response.data["appRevokeAccessScopes"]["revoked"]
        .as_array()
        .map(|list| list.iter().filter_map(|s| s["handle"].as_str().map(str::to_owned)).collect())
        .unwrap_or_default())
}
