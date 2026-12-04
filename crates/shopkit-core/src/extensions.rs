//! Server-side helpers for app extensions: theme app extensions (app embeds and app
//! blocks), web pixels, Shopify Flow actions and triggers, and Shopify Functions.
//!
//! UI extensions (admin, checkout, customer accounts, POS) call your backend with a
//! session token; verify those with [`crate::AppConfig::verify_extension_token`].

use serde::Deserialize;
use serde_json::{Value, json};

use crate::config::AppConfig;
use crate::graphql::{AdminClient, GraphqlError};
use crate::shop::ShopDomain;
use crate::signatures::{SignatureError, verify_webhook};

// ---------------------------------------------------------------------------------------
// Theme app extensions
// Source: https://shopify.dev/docs/apps/build/online-store/theme-app-extensions/configuration
// ---------------------------------------------------------------------------------------

/// A theme template to open in the theme editor.
fn template_param(template: Option<&str>) -> String {
    template.map(|t| format!("&template={}", urlencode(t))).unwrap_or_default()
}

fn urlencode(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes()).collect()
}

/// A theme editor link that turns on the app embed block `handle` (the Liquid file name
/// in `blocks/`, without `.liquid`). `template` is `product`, `collection`, `article`,
/// `blog`, or `None` for the home page.
pub fn enable_app_embed_url(shop: &ShopDomain, api_key: &str, handle: &str, template: Option<&str>) -> String {
    format!(
        "https://{}/admin/themes/current/editor?context=apps{}&activateAppId={}/{}",
        shop.as_str(),
        template_param(template),
        urlencode(api_key),
        urlencode(handle)
    )
}

/// Where a deep-linked app block goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlockTarget {
    /// A new Apps section on the template.
    NewAppsSection,
    /// The section with ID `main`.
    MainSection,
    /// A section group: `header`, `footer` or `aside`.
    SectionGroup(String),
    /// A section by its ID in the template JSON.
    SectionId(String),
}

impl BlockTarget {
    fn as_param(&self) -> String {
        match self {
            Self::NewAppsSection => "newAppsSection".to_owned(),
            Self::MainSection => "mainSection".to_owned(),
            Self::SectionGroup(group) => format!("sectionGroup:{group}"),
            Self::SectionId(id) => format!("sectionId:{id}"),
        }
    }
}

/// A theme editor link that adds the app block `handle` to a template.
pub fn add_app_block_url(
    shop: &ShopDomain,
    api_key: &str,
    handle: &str,
    template: Option<&str>,
    target: &BlockTarget,
) -> String {
    format!(
        "https://{}/admin/themes/current/editor?addAppBlockId={}/{}{}&target={}",
        shop.as_str(),
        urlencode(api_key),
        urlencode(handle),
        template_param(template),
        urlencode(&target.as_param())
    )
}

/// Whether an app embed block is on in the published theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmbedStatus {
    /// It is enabled.
    Enabled,
    /// The merchant turned it on before and has since turned it off.
    Disabled,
    /// It has never been turned on in this theme.
    NeverEnabled,
}

/// Removes `/* … */` comments, which Shopify puts at the top of `settings_data.json`.
fn strip_block_comments(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        match rest[start + 2..].find("*/") {
            Some(end) => rest = &rest[start + 2 + end + 2..],
            None => {
                rest = "";
                break;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Reads an app embed's status from the contents of `config/settings_data.json`.
/// `block_handle` is the embed's Liquid file name without `.liquid`.
pub fn embed_status_from_settings(settings_data: &str, block_handle: &str) -> EmbedStatus {
    let Ok(value) = serde_json::from_str::<Value>(&strip_block_comments(settings_data)) else {
        return EmbedStatus::NeverEnabled;
    };
    let needle = format!("/blocks/{block_handle}/");
    let Some(blocks) = value["current"]["blocks"].as_object() else { return EmbedStatus::NeverEnabled };
    let mut found = None;
    for block in blocks.values() {
        let kind = block["type"].as_str().unwrap_or_default();
        if kind.starts_with("shopify://apps/") && kind.contains(&needle) {
            if block["disabled"].as_bool() == Some(true) {
                found.get_or_insert(EmbedStatus::Disabled);
            } else {
                return EmbedStatus::Enabled;
            }
        }
    }
    found.unwrap_or(EmbedStatus::NeverEnabled)
}

/// Checks the published theme for an app embed. Needs the `read_themes` scope.
pub async fn app_embed_status(admin: &AdminClient, block_handle: &str) -> Result<EmbedStatus, GraphqlError> {
    let query = r#"query ShopKitThemeSettings {
  themes(roles: [MAIN], first: 1) {
    nodes { files(filenames: ["config/settings_data.json"], first: 1) {
      nodes { body { ... on OnlineStoreThemeFileBodyText { content } } }
    } }
  }
}"#;
    let response = admin.graphql(query).estimated_cost(10.0).send().await?;
    let content =
        response.data["themes"]["nodes"][0]["files"]["nodes"][0]["body"]["content"].as_str().unwrap_or_default();
    Ok(embed_status_from_settings(content, block_handle))
}

/// One app-data metafield: settings your theme app extension reads in Liquid as
/// `{{ app.metafields.<namespace>.<key> }}`.
#[derive(Debug, Clone)]
pub struct AppMetafield {
    /// Namespace, such as `settings`.
    pub namespace: String,
    /// Key, such as `badge_color`.
    pub key: String,
    /// Metafield type, such as `single_line_text_field`, `boolean` or `json`.
    pub kind: String,
    /// The value, as Shopify expects it for the type (a JSON string for `json`).
    pub value: String,
}

/// Writes app-data metafields on the app's installation, where theme app extensions can
/// read them (`app.metafields`) and nothing else can change them.
pub async fn set_app_metafields(admin: &AdminClient, fields: &[AppMetafield]) -> Result<(), GraphqlError> {
    if fields.is_empty() {
        return Ok(());
    }
    let owner = admin
        .graphql("query ShopKitAppInstallation { currentAppInstallation { id } }")
        .estimated_cost(1.0)
        .send()
        .await?;
    let owner_id = owner.data["currentAppInstallation"]["id"].as_str().ok_or(GraphqlError::BadResponse)?.to_owned();
    let metafields: Vec<Value> = fields
        .iter()
        .map(|f| json!({ "ownerId": owner_id, "namespace": f.namespace, "key": f.key, "type": f.kind, "value": f.value }))
        .collect();
    let mutation = r#"mutation ShopKitAppMetafields($metafields: [MetafieldsSetInput!]!) {
  metafieldsSet(metafields: $metafields) { metafields { id } userErrors { field message } }
}"#;
    let response = admin.graphql(mutation).variables(json!({ "metafields": metafields })).send().await?;
    let errors = response.user_errors("metafieldsSet");
    if errors.is_empty() { Ok(()) } else { Err(GraphqlError::Errors(Value::Array(errors))) }
}

// ---------------------------------------------------------------------------------------
// Web pixels
// Source: https://shopify.dev/docs/api/admin-graphql/latest/mutations/webPixelCreate
// ---------------------------------------------------------------------------------------

/// Creates the app's web pixel on the shop with `settings`, or updates it when it exists.
/// The settings must match the schema in the pixel's `shopify.extension.toml`. Needs the
/// `write_pixels` and `read_customer_events` scopes. Returns the pixel's ID.
pub async fn upsert_web_pixel(admin: &AdminClient, settings: &Value) -> Result<String, GraphqlError> {
    let existing = admin
        .graphql("query ShopKitWebPixel { webPixel { id } }")
        .estimated_cost(2.0)
        .send()
        .await
        .ok()
        .and_then(|r| r.data["webPixel"]["id"].as_str().map(str::to_owned));
    let settings = settings.to_string();
    let (mutation, field, variables) = match &existing {
        Some(id) => (
            r#"mutation ShopKitPixelUpdate($id: ID!, $webPixel: WebPixelInput!) {
  webPixelUpdate(id: $id, webPixel: $webPixel) { webPixel { id } userErrors { field message } }
}"#,
            "webPixelUpdate",
            json!({ "id": id, "webPixel": { "settings": settings } }),
        ),
        None => (
            r#"mutation ShopKitPixelCreate($webPixel: WebPixelInput!) {
  webPixelCreate(webPixel: $webPixel) { webPixel { id } userErrors { field message } }
}"#,
            "webPixelCreate",
            json!({ "webPixel": { "settings": settings } }),
        ),
    };
    let response = admin.graphql(mutation).variables(variables).send().await?;
    let errors = response.user_errors(field);
    if !errors.is_empty() {
        return Err(GraphqlError::Errors(Value::Array(errors)));
    }
    response.data[field]["webPixel"]["id"].as_str().map(str::to_owned).ok_or(GraphqlError::BadResponse)
}

// ---------------------------------------------------------------------------------------
// Shopify Flow
// Source: https://shopify.dev/docs/apps/build/flow/actions/endpoints
// ---------------------------------------------------------------------------------------

/// A verified request from Shopify Flow to one of your action endpoints.
#[derive(Debug, Clone, Deserialize)]
pub struct FlowActionRequest {
    /// The shop's numeric ID.
    #[serde(default)]
    pub shop_id: Value,
    /// The shop's domain.
    pub shopify_domain: String,
    /// The run's ID. Use it as an idempotency key.
    #[serde(default)]
    pub action_run_id: Option<String>,
    /// The action's handle, from its `shopify.extension.toml`.
    #[serde(default)]
    pub handle: Option<String>,
    /// The fields the merchant configured.
    #[serde(default)]
    pub properties: Value,
    /// Present when the action has a custom configuration page.
    #[serde(default)]
    pub step_reference: Option<String>,
}

impl FlowActionRequest {
    /// The shop, validated.
    pub fn shop(&self) -> Option<ShopDomain> {
        ShopDomain::parse(&self.shopify_domain).ok()
    }
}

/// Why a Flow request was refused.
#[derive(Debug, thiserror::Error)]
pub enum FlowError {
    /// The HMAC is missing or wrong.
    #[error(transparent)]
    Signature(#[from] SignatureError),
    /// The body is not a Flow action payload.
    #[error("the Flow request body is not valid")]
    BadBody,
}

/// Verifies a Flow action request (signed like a webhook, with `X-Shopify-Hmac-Sha256`
/// over the raw body) and parses it.
pub fn verify_flow_action(
    config: &AppConfig,
    hmac_header: Option<&str>,
    body: &[u8],
) -> Result<FlowActionRequest, FlowError> {
    verify_webhook(&config.signing_secrets(), body, hmac_header)?;
    serde_json::from_slice(body).map_err(|_| FlowError::BadBody)
}

/// Starts a Flow trigger for the shop: `handle` is the trigger extension's handle and
/// `payload` its fields.
pub async fn flow_trigger(admin: &AdminClient, handle: &str, payload: &Value) -> Result<(), GraphqlError> {
    let mutation = r#"mutation ShopKitFlowTrigger($handle: String!, $payload: JSON!) {
  flowTriggerReceive(handle: $handle, payload: $payload) { userErrors { field message } }
}"#;
    let response = admin.graphql(mutation).variables(json!({ "handle": handle, "payload": payload })).send().await?;
    let errors = response.user_errors("flowTriggerReceive");
    if errors.is_empty() { Ok(()) } else { Err(GraphqlError::Errors(Value::Array(errors))) }
}

// ---------------------------------------------------------------------------------------
// Shopify Functions
// Source: https://shopify.dev/docs/apps/build/functions
// ---------------------------------------------------------------------------------------

/// A function deployed by an app on the shop.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShopifyFunction {
    /// The function's ID, used when creating discounts or customizations.
    pub id: String,
    /// Its title.
    pub title: String,
    /// The API it implements, such as `discount` or `cart_transform`.
    #[serde(default)]
    pub api_type: String,
}

/// Lists this app's functions on the shop.
pub async fn list_functions(admin: &AdminClient) -> Result<Vec<ShopifyFunction>, GraphqlError> {
    let response = admin
        .graphql("query ShopKitFunctions { shopifyFunctions(first: 50) { nodes { id title apiType } } }")
        .send()
        .await?;
    serde_json::from_value(response.data["shopifyFunctions"]["nodes"].clone()).map_err(|_| GraphqlError::BadResponse)
}

/// Creates an automatic discount that runs one of your discount functions. Returns the
/// discount's ID. `starts_at` is an ISO 8601 time.
pub async fn create_automatic_discount(
    admin: &AdminClient,
    function_id: &str,
    title: &str,
    starts_at: &str,
) -> Result<String, GraphqlError> {
    let mutation = r#"mutation ShopKitDiscount($discount: DiscountAutomaticAppInput!) {
  discountAutomaticAppCreate(automaticAppDiscount: $discount) {
    automaticAppDiscount { discountId }
    userErrors { field message }
  }
}"#;
    let response = admin
        .graphql(mutation)
        .variables(json!({ "discount": { "title": title, "functionId": function_id, "startsAt": starts_at } }))
        .send()
        .await?;
    let errors = response.user_errors("discountAutomaticAppCreate");
    if !errors.is_empty() {
        return Err(GraphqlError::Errors(Value::Array(errors)));
    }
    response.data["discountAutomaticAppCreate"]["automaticAppDiscount"]["discountId"]
        .as_str()
        .map(str::to_owned)
        .ok_or(GraphqlError::BadResponse)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn deep_links() {
        let shop = ShopDomain::parse("cool.myshopify.com").unwrap();
        assert_eq!(
            enable_app_embed_url(&shop, "key", "app-embed", None),
            "https://cool.myshopify.com/admin/themes/current/editor?context=apps&activateAppId=key/app-embed"
        );
        assert_eq!(
            enable_app_embed_url(&shop, "key", "app-embed", Some("product")),
            "https://cool.myshopify.com/admin/themes/current/editor?context=apps&template=product&activateAppId=key/app-embed"
        );
        assert_eq!(
            add_app_block_url(&shop, "key", "reviews", Some("product"), &BlockTarget::SectionGroup("footer".into())),
            "https://cool.myshopify.com/admin/themes/current/editor?addAppBlockId=key/reviews&template=product&target=sectionGroup%3Afooter"
        );
    }

    #[test]
    fn embed_status_reads_settings_data() {
        let settings = r#"/*
 * ------------------------------------------------------------
 * IMPORTANT: The contents of this file are auto-generated.
 * ------------------------------------------------------------
 */
{"current": {"blocks": {
  "1": {"type": "shopify://apps/my-app/blocks/app-embed/abc-123", "disabled": false, "settings": {}},
  "2": {"type": "shopify://apps/my-app/blocks/old-embed/def-456", "disabled": true, "settings": {}}
}}}"#;
        assert_eq!(embed_status_from_settings(settings, "app-embed"), EmbedStatus::Enabled);
        assert_eq!(embed_status_from_settings(settings, "old-embed"), EmbedStatus::Disabled);
        assert_eq!(embed_status_from_settings(settings, "missing"), EmbedStatus::NeverEnabled);
        assert_eq!(embed_status_from_settings("not json", "app-embed"), EmbedStatus::NeverEnabled);
    }
}
