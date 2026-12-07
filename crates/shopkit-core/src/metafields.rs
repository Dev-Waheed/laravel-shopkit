//! Metafields on any owner (products, customers, orders, the shop, …) and metaobjects.
//! For app-data metafields read by theme app extensions, see
//! [`crate::extensions::set_app_metafields`].
//!
//! Every function turns Shopify's `userErrors` into [`GraphqlError::Errors`].
//!
//! Sources:
//! - <https://shopify.dev/docs/api/admin-graphql/latest/mutations/metafieldsSet>
//! - <https://shopify.dev/docs/api/admin-graphql/latest/mutations/metafieldsDelete>
//! - <https://shopify.dev/docs/api/admin-graphql/latest/mutations/metaobjectUpsert>
//! - <https://shopify.dev/docs/api/admin-graphql/latest/queries/metaobjectByHandle>

use serde::Deserialize;
use serde_json::{Value, json};

use crate::graphql::{AdminClient, GraphqlError, GraphqlResponse};

fn check(response: &GraphqlResponse, mutation: &str) -> Result<(), GraphqlError> {
    let errors = response.user_errors(mutation);
    if errors.is_empty() { Ok(()) } else { Err(GraphqlError::Errors(Value::Array(errors))) }
}

/// One metafield to write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetafieldInput {
    /// The owner's global ID, such as `gid://shopify/Product/1`.
    pub owner_id: String,
    /// Namespace, such as `custom` or `$app:settings`.
    pub namespace: String,
    /// Key, such as `care_guide`.
    pub key: String,
    /// Metafield type, such as `single_line_text_field`, `boolean` or `json`.
    pub kind: String,
    /// The value, as Shopify expects it for the type (a JSON string for `json`).
    pub value: String,
}

/// Which metafield to delete.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetafieldKey {
    /// The owner's global ID.
    pub owner_id: String,
    /// Namespace.
    pub namespace: String,
    /// Key.
    pub key: String,
}

/// Creates or updates metafields, on one owner or several. Shopify takes at most 25 per
/// call, so longer lists go in batches of 25; each batch is atomic (if one metafield in
/// it fails, none of that batch is written) and an error stops the remaining batches.
/// Returns the metafields' IDs.
pub async fn set_metafields(admin: &AdminClient, fields: &[MetafieldInput]) -> Result<Vec<String>, GraphqlError> {
    if fields.is_empty() {
        return Ok(Vec::new());
    }
    let metafields: Vec<Value> = fields
        .iter()
        .map(|f| {
            json!({ "ownerId": f.owner_id, "namespace": f.namespace, "key": f.key, "type": f.kind, "value": f.value })
        })
        .collect();
    let mutation = r#"mutation ShopKitMetafieldsSet($metafields: [MetafieldsSetInput!]!) {
  metafieldsSet(metafields: $metafields) { metafields { id } userErrors { field message code } }
}"#;
    // Shopify takes at most 25 metafields per call; each batch is all or nothing.
    let mut ids = Vec::with_capacity(metafields.len());
    for batch in metafields.chunks(METAFIELDS_PER_CALL) {
        let response = admin.graphql(mutation).variables(json!({ "metafields": batch })).send().await?;
        check(&response, "metafieldsSet")?;
        let list = response.data["metafieldsSet"]["metafields"].as_array().ok_or(GraphqlError::BadResponse)?;
        ids.extend(list.iter().filter_map(|m| m["id"].as_str().map(str::to_owned)));
    }
    Ok(ids)
}

/// Shopify's limit for `metafieldsSet`.
pub const METAFIELDS_PER_CALL: usize = 25;

/// Deletes metafields. Returns how many existed and were deleted.
pub async fn delete_metafields(admin: &AdminClient, keys: &[MetafieldKey]) -> Result<usize, GraphqlError> {
    if keys.is_empty() {
        return Ok(0);
    }
    let metafields: Vec<Value> =
        keys.iter().map(|k| json!({ "ownerId": k.owner_id, "namespace": k.namespace, "key": k.key })).collect();
    let mutation = r#"mutation ShopKitMetafieldsDelete($metafields: [MetafieldIdentifierInput!]!) {
  metafieldsDelete(metafields: $metafields) { deletedMetafields { ownerId namespace key } userErrors { field message } }
}"#;
    let response = admin.graphql(mutation).variables(json!({ "metafields": metafields })).send().await?;
    check(&response, "metafieldsDelete")?;
    Ok(response.data["metafieldsDelete"]["deletedMetafields"]
        .as_array()
        .map_or(0, |list| list.iter().filter(|m| !m.is_null()).count()))
}

/// A metaobject's field.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct MetaobjectField {
    /// The field definition's key.
    pub key: String,
    /// The value, as Shopify stores it, or `None` when empty.
    #[serde(default)]
    pub value: Option<String>,
}

/// A metaobject.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Metaobject {
    /// Its global ID.
    pub id: String,
    /// Its handle, unique within the type.
    pub handle: String,
    /// The metaobject type, such as `$app:author`.
    #[serde(rename = "type")]
    pub kind: String,
    /// Its fields.
    #[serde(default)]
    pub fields: Vec<MetaobjectField>,
}

impl Metaobject {
    /// The value of the field `key`, if it is set.
    pub fn field(&self, key: &str) -> Option<&str> {
        self.fields.iter().find(|f| f.key == key).and_then(|f| f.value.as_deref())
    }
}

const METAOBJECT_FIELDS: &str = "id handle type fields { key value }";

/// Creates the metaobject of type `kind` with `handle`, or updates it when it exists.
/// Fields not listed keep their values. The type's definition must already exist.
pub async fn upsert_metaobject(
    admin: &AdminClient,
    kind: &str,
    handle: &str,
    fields: &[(&str, &str)],
) -> Result<Metaobject, GraphqlError> {
    let fields: Vec<Value> = fields.iter().map(|(key, value)| json!({ "key": key, "value": value })).collect();
    let mutation = format!(
        "mutation ShopKitMetaobjectUpsert($handle: MetaobjectHandleInput!, $metaobject: MetaobjectUpsertInput!) {{
  metaobjectUpsert(handle: $handle, metaobject: $metaobject) {{ metaobject {{ {METAOBJECT_FIELDS} }} userErrors {{ field message code }} }}
}}"
    );
    let response = admin
        .graphql(mutation)
        .variables(json!({ "handle": { "type": kind, "handle": handle }, "metaobject": { "fields": fields } }))
        .send()
        .await?;
    check(&response, "metaobjectUpsert")?;
    serde_json::from_value(response.data["metaobjectUpsert"]["metaobject"].clone())
        .map_err(|_| GraphqlError::BadResponse)
}

/// The metaobject of type `kind` with `handle`, or `None` when there is none.
pub async fn metaobject_by_handle(
    admin: &AdminClient,
    kind: &str,
    handle: &str,
) -> Result<Option<Metaobject>, GraphqlError> {
    let query = format!(
        "query ShopKitMetaobject($handle: MetaobjectHandleInput!) {{ metaobjectByHandle(handle: $handle) {{ {METAOBJECT_FIELDS} }} }}"
    );
    let response =
        admin.graphql(query).variables(json!({ "handle": { "type": kind, "handle": handle } })).send().await?;
    let node = response.data["metaobjectByHandle"].clone();
    if node.is_null() {
        return Ok(None);
    }
    serde_json::from_value(node).map(Some).map_err(|_| GraphqlError::BadResponse)
}
