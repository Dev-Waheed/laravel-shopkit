# Recipes

Short, complete answers to common tasks. Each assumes the provider is registered and the route is in the right group (`web` for pages, `api` for JSON).

## List products in the embedded app

```rust
pub async fn products(shop: VerifiedShop) -> laravel::Result<Json<Value>> {
    let response = shop
        .admin()
        .graphql("query { products(first: 25, sortKey: UPDATED_AT, reverse: true) { nodes { id title status } } }")
        .send()
        .await
        .map_err(|e| laravel::abort_with(502, e.to_string()))?;
    Ok(Json(response.data["products"]["nodes"].clone()))
}
```

## Update something with a mutation

```rust
let response = shop.admin()
    .graphql("mutation($input: ProductInput!) { productUpdate(input: $input) { product { id } userErrors { field message } } }")
    .variables(json!({ "input": { "id": id, "title": title } }))
    .send().await?;
let errors = response.user_errors("productUpdate");
```

## Import the catalogue after install

```rust
ShopKitServiceProvider::new().on_install(async |event| {
    ImportCatalogue { shop: event.shop.to_string() }.dispatch().await?;
    Ok(())
})
```

```rust
#[job]
impl ImportCatalogue {
    async fn handle(self, shopkit: Inject<shopkit::ShopKit>) -> laravel::Result<()> {
        let shop = shopkit::ShopDomain::parse(&self.shop).map_err(|e| laravel::abort_with(500, e.to_string()))?;
        let admin = shopkit.admin_for_installed(&shop);
        let id = admin.start_bulk_query("{ products { edges { node { id title } } } }").await
            .map_err(|e| laravel::abort_with(502, e.to_string()))?;
        // Store `id`; finish in the bulk_operations/finish webhook handler.
        Ok(())
    }
}
```

## React to new orders

```rust
.on_webhook("orders/create", async |event| {
    let order = &event.payload;
    let total = order["total_price"].as_str().unwrap_or("0");
    tracing::info!(shop = %event.shop, total, "new order");
    Ok(())
})
```

Subscribe in `shopify.app.toml` (`topics = ["orders/create"]`) or with `SHOPKIT_WEBHOOKS=orders/create`.

## Delete a shop's data when asked

```rust
.on_shop_redact(async |event| {
    db::table("my_app_settings").filter(col("shop").eq(event.shop.as_str())).delete().await?;
    Ok(())
})
.on_webhook("customers/redact", async |event| {
    let customer_id = event.payload["customer"]["id"].as_u64().unwrap_or_default();
    db::table("my_app_notes").filter(col("customer_id").eq(customer_id as i64)).delete().await?;
    Ok(())
})
```

## A paid feature

```rust
pub async fn export(paid: Subscribed) -> laravel::Result<Json<Value>> {
    // Only shops with an active plan (or grandfathered / free-access shops) get here.
    // ...
}
```

The frontend opens `plan_url` from the `402` with `open(planUrl, "_top")`.

## Settings the theme extension can read

```rust
use shopkit::core::extensions::{AppMetafield, set_app_metafields};

pub async fn save_settings(shop: VerifiedShop, Json(input): Json<Value>) -> laravel::Result<StatusCode> {
    set_app_metafields(shop.admin(), &[AppMetafield {
        namespace: "settings".into(),
        key: "badge_color".into(),
        kind: "single_line_text_field".into(),
        value: input["badge_color"].as_str().unwrap_or("#000000").to_owned(),
    }]).await.map_err(|e| laravel::abort_with(502, e.to_string()))?;
    Ok(StatusCode::NO_CONTENT)
}
```

In Liquid: `{{ app.metafields.settings.badge_color }}`.

## Nudge merchants to turn on the app embed

```rust
use shopkit::core::extensions::{EmbedStatus, app_embed_status};

pub async fn onboarding(shop: VerifiedShop, shopkit: Inject<shopkit::ShopKit>) -> laravel::Result<Json<Value>> {
    let status = app_embed_status(shop.admin(), "app-embed").await.map_err(|e| laravel::abort_with(502, e.to_string()))?;
    Ok(Json(json!({
        "embed_enabled": status == EmbedStatus::Enabled,
        "enable_url": shopkit.enable_app_embed_url(shop.shop(), "app-embed", None),
    })))
}
```

## A checkout extension endpoint

```rust
pub async fn loyalty_points(request: ExtensionRequest) -> laravel::Result<Json<Value>> {
    let Some(customer) = request.customer_id() else {
        return Ok(Json(json!({ "points": null })));
    };
    // Look up points for (request.shop(), customer).
    Ok(Json(json!({ "points": 120 })))
}
```

## A Flow action

```rust
pub async fn add_tag(action: FlowAction) -> laravel::Result<Response> {
    let order_id = action.properties()["order_id"].as_str().unwrap_or_default().to_owned();
    let admin = action.admin().await?;
    admin.graphql("mutation($id: ID!, $tags: [String!]!) { tagsAdd(id: $id, tags: $tags) { userErrors { message } } }")
        .variables(json!({ "id": order_id, "tags": ["flow"] }))
        .send().await.map_err(|e| laravel::abort_with(502, e.to_string()))?;
    Ok(StatusCode::OK.into_response())
}
```

## Work through every installed shop

```rust
for shop in shopkit::shops::installed().await? {
    SyncShop { shop: shop.to_string() }.dispatch().await?;
}
```

## Serve several client stores from one deployment

```dotenv
SHOPKIT_SHOP_APPS=acme=client_id_a:secret_a;globex=client_id_b:secret_b
```

Render the right API key in your shell with `shopkit.app_config().client_id_for(shop)`.

---
<sub>This page is generated from [`docs/recipes.md`](https://github.com/Dev-Waheed/laravel-shopkit/blob/main/docs/recipes.md). Edit it there.</sub>
