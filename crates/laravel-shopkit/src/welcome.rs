//! A starter home page that shows ShopKit is installed and working, for apps that have
//! no UI of their own yet.
//!
//! ```ignore
//! route.get("/", shopkit::welcome);
//! ```

use laravel::axum::response::Html;
use laravel::container::Inject;

use crate::app_bridge::app_bridge_head;
use crate::extract::{EmbeddedPage, escape_html};
use crate::routes::webhook_path;
use crate::service::ShopKit;

/// `GET /`: the starter page. Point `/` at your own handler when you build your UI.
pub async fn welcome(page: EmbeddedPage, shopkit: Inject<ShopKit>) -> laravel::Result<Html<String>> {
    welcome_page(&page, &shopkit, &[]).await
}

/// The starter page with App Bridge navigation links, given as `(label, path)` pairs.
pub async fn welcome_page(
    page: &EmbeddedPage,
    shopkit: &ShopKit,
    nav: &[(&str, &str)],
) -> laravel::Result<Html<String>> {
    let shop = page.shop.shop();
    let token = shopkit.tokens().fresh_offline(shop).await?;
    let status = crate::shops::status(shop).await?.unwrap_or_else(|| "installed".to_owned());
    let config = shopkit.app_config();

    let nav = if nav.is_empty() {
        String::new()
    } else {
        let links: String = nav
            .iter()
            .map(|(label, path)| format!(r#"<s-link href="{}">{}</s-link>"#, escape_html(path), escape_html(label)))
            .collect();
        format!(r#"<s-app-nav><s-link href="/" rel="home">Home</s-link>{links}</s-app-nav>"#)
    };
    let token_kind = if token.is_expiring() { "Expiring, refreshed automatically" } else { "Non-expiring" };
    let rows = [
        ("Shop", escape_html(shop.as_str())),
        ("Status", format!(r#"<s-badge tone="success">{}</s-badge>"#, escape_html(&status))),
        ("Session token", r#"<s-badge tone="success">Verified</s-badge>"#.to_owned()),
        ("Access token", token_kind.to_owned()),
        ("Scopes", escape_html(&token.scopes.replace(',', ", "))),
        ("Webhooks", format!("/api{}", escape_html(&webhook_path(&shopkit.settings().route_prefix)))),
        ("API version", escape_html(&config.api_version)),
    ];
    let rows: String = rows
        .iter()
        .map(|(label, value)| {
            format!(
                "<s-table-row><s-table-cell>{label}</s-table-cell><s-table-cell>{value}</s-table-cell></s-table-row>"
            )
        })
        .collect();

    Ok(Html(format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
{head}
<script src="https://cdn.shopify.com/shopifycloud/polaris.js"></script>
</head>
<body>
{nav}
<s-page heading="ShopKit" inlineSize="small">
  <s-banner tone="success" heading="ShopKit is installed">Everything is working on {shop}.</s-banner>
  <s-section>
    <s-table>
      <s-table-header-row><s-table-header listSlot="primary">Check</s-table-header><s-table-header listSlot="labeled">Result</s-table-header></s-table-header-row>
      <s-table-body>{rows}</s-table-body>
    </s-table>
  </s-section>
  <s-section>
    <s-paragraph color="subdued">This page is a placeholder. Point <s-text type="strong">/</s-text> at your own page in <s-text type="strong">src/routes/web.rs</s-text>.</s-paragraph>
  </s-section>
</s-page>
</body>
</html>"#,
        head = app_bridge_head(config.client_id_for(shop)),
        shop = escape_html(shop.as_str()),
    )))
}
