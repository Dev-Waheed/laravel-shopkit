//! The `<head>` tags that load App Bridge in an embedded page.
//!
//! App Bridge reads the app's client ID from `<meta name="shopify-api-key">`, and its
//! script must be the first script on the page, loaded without `async` or `defer`.
//! Source: <https://shopify.dev/docs/api/app-bridge-library>
//!
//! ```ignore
//! pub async fn home(page: EmbeddedPage) -> laravel::Result<Html<String>> {
//!     let head = page.app_bridge_head().await?;
//!     Ok(Html(format!("<!DOCTYPE html><html><head>{head}{}</head><body>..</body></html>", shopkit::POLARIS_SCRIPT)))
//! }
//! ```

use crate::extract::{EmbeddedPage, escape_html};
use crate::service::ShopKit;

/// The App Bridge script tag.
pub const APP_BRIDGE_SCRIPT: &str = r#"<script src="https://cdn.shopify.com/shopifycloud/app-bridge.js"></script>"#;

/// The Polaris 2 web components script tag (`<s-page>`, `<s-button>` and the rest). Put
/// it after [`app_bridge_head`]. Load one Polaris bundle per page.
/// Source: <https://shopify.dev/docs/apps/build/app-home/polaris2>
pub const POLARIS_SCRIPT: &str = r#"<script src="https://cdn.shopify.com/shopifycloud/polaris-2.js"></script>"#;

/// The `shopify-api-key` meta tag (with `api_key` HTML-escaped) followed by the App Bridge
/// script tag. Put it first in `<head>`. For a shop served by a per-shop app, pass
/// `app_config().client_id_for(shop)`, or use [`EmbeddedPage::app_bridge_head`].
pub fn app_bridge_head(api_key: &str) -> String {
    format!(r#"<meta name="shopify-api-key" content="{}">{APP_BRIDGE_SCRIPT}"#, escape_html(api_key))
}

impl EmbeddedPage {
    /// [`app_bridge_head`] with the client ID of the app that serves this shop.
    pub async fn app_bridge_head(&self) -> laravel::Result<String> {
        let shopkit = laravel::resolve::<ShopKit>().await?;
        Ok(app_bridge_head(shopkit.app_config().client_id_for(self.shop.shop())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_key_is_escaped_and_the_meta_tag_comes_first() {
        let head = app_bridge_head(r#"abc"><script>x</script>"#);
        assert!(
            head.starts_with(r#"<meta name="shopify-api-key" content="abc&quot;&gt;&lt;script&gt;x&lt;/script&gt;">"#)
        );
        assert!(head.ends_with(APP_BRIDGE_SCRIPT));
        assert!(!head.contains("polaris.js"));
    }
}
