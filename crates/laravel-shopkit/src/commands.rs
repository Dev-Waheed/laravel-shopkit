//! Console commands.

use laravel::console::{Console, command};
use laravel::container::Inject;
use laravel::db::{self, col};
use shopkit_core::shop::ShopDomain;
use shopkit_core::webhooks::{is_valid_topic, toml_snippet_for, topics};

use crate::jobs::{MigrateShopToken, RenewShopToken, SyncWebhooks};
use crate::service::ShopKit;

/// Check ShopKit's settings and shopify.app.toml, and print what to put in shopify.app.toml.
#[command("shopkit:doctor")]
pub async fn doctor(
    /// Folder with shopify.app.toml and shopify.app.*.toml (default: the working directory).
    #[arg(long, default_value = ".")]
    dir: String,
    console: &mut Console,
    shopkit: Inject<ShopKit>,
) -> laravel::Result<u8> {
    let config = shopkit.app_config();
    let mut problems = config.problems();
    if shopkit.settings().app_handle.is_empty() {
        problems.push("SHOPIFY_APP_HANDLE is empty, so plan checks cannot link to the plan page".to_owned());
    }
    if !shopkit.settings().shop_base_override.is_empty() {
        problems.push("SHOPKIT_SHOP_BASE_OVERRIDE is set; use it only in tests".to_owned());
    }

    console.line(format!("App URL:      {}", config.app_url));
    console.line(format!("API version:  {}", config.api_version));
    console.line(format!("Webhook URL:  {}", shopkit.webhook_url()));
    console.line(format!("Bounce page:  {}", crate::routes::bounce_path(&shopkit.settings().route_prefix)));
    let base = config.app_url.as_str().trim_end_matches('/');
    console.line(format!(
        "OAuth callback (redirect_urls): {base}/api{}",
        crate::auth::callback_path(&shopkit.settings().route_prefix)
    ));
    if let Some(shop) = shopkit.single_store() {
        console.line(format!("Custom app store: {shop}"));
    } else if !shopkit.settings().shop_domain.is_empty() {
        problems.push("SHOPIFY_SHOP_DOMAIN is set but invalid, or SHOPIFY_ACCESS_TOKEN is missing".to_owned());
    }
    match shopkit.settings().app_key() {
        Ok(Some(key)) => console.line(format!("App-only tokens: on (key {})", key.kid())),
        Ok(None) => console.line("App-only tokens: off (run `shopkit:app-key` so shops survive a lost refresh token)"),
        Err(error) => problems.push(format!("SHOPIFY_APP_PRIVATE_KEY: {error}")),
    }
    let per_shop = per_shop_topics(&shopkit);
    let handled = toml_topics(&shopkit, &per_shop);
    for topic in [topics::CUSTOMERS_DATA_REQUEST, topics::CUSTOMERS_REDACT] {
        if !shopkit.hooks.has_webhook_handler(topic) {
            console.warn(format!(
                "No on_webhook handler for {topic}: ShopKit answers 200 and does nothing. \
                 Add one that looks up or deletes the customer's data (App Store review checks it)."
            ));
        }
    }
    for warning in app_toml_warnings(std::path::Path::new(&dir), &handled, &per_shop) {
        console.warn(warning);
    }
    console.line("");
    console.line("Add this to shopify.app.toml (`uri` is relative to application_url):");
    console.line(toml_snippet_for(
        &config.api_version,
        &webhook_endpoint(&shopkit),
        handled.iter().map(String::as_str),
    ));
    let host = config.app_url.host_str().unwrap_or("app.example.com");
    console.line(format!(
        "# Required from December 8, 2026 for public apps with a theme app extension, an app\n\
         # proxy, online store script tags, write_themes or an open web pixel. List the servers\n\
         # that storefront code calls; allowed_sources = [] if it calls none.\n\
         [network_access]\nallowed_sources = [\"https://{host}\"]\nallowed_navigation_hosts = [\"{host}\"]\n"
    ));
    console.line("Then run `shopify app deploy` and `shopify app security check`.");
    console.line("In the Dev Dashboard: set an IP allowlist for your servers, and declare that the app");
    console.line("uses only expiring Admin API tokens once `shopkit:migrate-tokens --dry-run` lists no shops.");

    if problems.is_empty() {
        console.info("ShopKit looks good.");
        Ok(0)
    } else {
        for problem in &problems {
            console.error(problem.clone());
        }
        Ok(1)
    }
}

/// Move shops with legacy non-expiring offline tokens to expiring tokens. One-way:
/// Shopify revokes each legacy token it exchanges. ShopKit keeps a copy for seven days
/// so `shopkit:recover-token` can restore a shop whose new token was lost.
#[command("shopkit:migrate-tokens")]
pub async fn migrate_tokens(
    /// Only list the shops that would be migrated.
    #[arg(long)]
    dry_run: bool,
    /// Only this shop.
    #[arg(long)]
    shop: Option<String>,
    /// Queue one job per shop instead of migrating now.
    #[arg(long)]
    queue: bool,
    console: &mut Console,
    shopkit: Inject<ShopKit>,
) -> laravel::Result<u8> {
    let shops: Vec<String> = if uses_cache_store(&shopkit) {
        installed_shops(shop.as_deref()).await?
    } else {
        let mut query = db::table("shopkit_offline_tokens").filter(col("access_expires_at").is_null());
        if let Some(shop) = &shop {
            let shop = ShopDomain::parse(shop).map_err(|e| laravel::abort_with(422, e.to_string()))?;
            query = query.filter(col("shop_domain").eq(shop.as_str()));
        }
        query.pluck("shop_domain").await?
    };
    if shops.is_empty() {
        console.info("Every shop already has an expiring token.");
        return Ok(0);
    }
    let mut failures = 0;
    for domain in shops {
        let Ok(shop) = ShopDomain::parse(&domain) else { continue };
        if dry_run {
            console.line(format!("would migrate {shop}"));
        } else if queue {
            MigrateShopToken { shop: shop.to_string() }.dispatch().await?;
            console.line(format!("queued {shop}"));
        } else {
            match shopkit.tokens().migrate_legacy(&shop).await {
                Ok(true) => console.line(format!("migrated {shop}")),
                Ok(false) => console.line(format!("skipped {shop}")),
                Err(error) => {
                    failures += 1;
                    console.error(format!("{shop}: {error}"));
                }
            }
        }
    }
    Ok(u8::from(failures > 0))
}

/// Recover a shop whose migrated token was lost, from the legacy token ShopKit kept
/// before migrating. Works for seven days after the migration; for later losses the
/// merchant must open the app again. Only run it for a shop whose token is broken.
#[command("shopkit:recover-token")]
pub async fn recover_token(
    /// The shop, such as cool-store.myshopify.com.
    shop: String,
    console: &mut Console,
    shopkit: Inject<ShopKit>,
) -> laravel::Result<u8> {
    let shop = ShopDomain::parse(&shop).map_err(|e| laravel::abort_with(422, e.to_string()))?;
    match shopkit.tokens().recover_migration(&shop).await {
        Ok(true) => {
            console.info(format!("recovered {shop}"));
            Ok(0)
        }
        Ok(false) => {
            console.error(format!(
                "{shop}: no legacy token from the last seven days; the merchant has to open the app to reconnect"
            ));
            Ok(1)
        }
        Err(error) => {
            console.error(format!("{shop}: {error}"));
            Ok(1)
        }
    }
}

/// Delete the app's storefront script tags from installed shops. Shopify refuses new
/// script tags since October 1, 2026 and stops running old ones on March 1, 2027, and
/// stores that still carry them warn merchants when they install the app. Move the
/// script to a theme app extension or web pixel first.
#[command("shopkit:remove-script-tags")]
pub async fn remove_script_tags(
    /// Only this shop.
    #[arg(long)]
    shop: Option<String>,
    console: &mut Console,
    shopkit: Inject<ShopKit>,
) -> laravel::Result<u8> {
    let shops = match &shop {
        Some(shop) => vec![ShopDomain::parse(shop).map_err(|e| laravel::abort_with(422, e.to_string()))?],
        None => crate::shops::installed().await?,
    };
    let mut failures = 0;
    for shop in shops {
        match shopkit_core::webhooks::remove_script_tags(&shopkit.admin_for_installed(&shop)).await {
            Ok(0) => console.line(format!("{shop}: none")),
            Ok(n) => console.line(format!("{shop}: removed {n}")),
            Err(error) => {
                failures += 1;
                console.error(format!("{shop}: {error}"));
            }
        }
    }
    Ok(u8::from(failures > 0))
}

/// Create the key pair for application-only access tokens. Writes the private key to a
/// file and prints the public key (JWK) to add in the Dev Dashboard under Settings →
/// Credentials → Public keys, plus the settings for your `.env`.
#[command("shopkit:app-key")]
pub async fn app_key(
    /// Key ID to register the public key under.
    #[arg(long, default_value = "shopkit-1")]
    kid: String,
    /// Where to write the private key.
    #[arg(long, default_value = "storage/shopkit-app-key.pem")]
    path: String,
    /// Replace an existing file.
    #[arg(long)]
    force: bool,
    console: &mut Console,
) -> laravel::Result<u8> {
    let target = std::path::Path::new(&path);
    if target.exists() && !force {
        console.error(format!("{path} already exists; pass --force to replace it"));
        return Ok(1);
    }
    let key = shopkit_core::app_only::AppKey::generate(&kid).map_err(|e| laravel::abort_with(500, e.to_string()))?;
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|e| laravel::abort_with(500, e.to_string()))?;
    }
    std::fs::write(target, key.to_pem()).map_err(|e| laravel::abort_with(500, e.to_string()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(target, std::fs::Permissions::from_mode(0o600));
    }
    console.info(format!("Private key written to {path}. Keep it out of git."));
    console.line("");
    console.line("1. Dev Dashboard → your app → Settings → Credentials → Public keys → add this JWK:");
    console.line(serde_json::to_string_pretty(&key.public_jwk()).unwrap_or_default());
    console.line("");
    console.line("2. Add to .env:");
    console.line(format!("SHOPIFY_APP_KEY_ID={kid}"));
    console.line(format!("SHOPIFY_APP_PRIVATE_KEY_PATH={path}"));
    Ok(0)
}

/// Renew expiring tokens whose refresh token runs out soon, so shops that have not
/// opened the app for weeks keep working. Schedule it daily.
#[command("shopkit:refresh-tokens")]
pub async fn refresh_tokens(
    /// Renew refresh tokens that expire within this many days (default: SHOPKIT_RENEWAL_DAYS).
    #[arg(long)]
    days: Option<i64>,
    /// Only list the shops that would be renewed.
    #[arg(long)]
    dry_run: bool,
    /// Only this shop.
    #[arg(long)]
    shop: Option<String>,
    /// Queue one job per shop instead of renewing now.
    #[arg(long)]
    queue: bool,
    console: &mut Console,
    shopkit: Inject<ShopKit>,
) -> laravel::Result<u8> {
    let days = days.unwrap_or(shopkit.settings().renewal_days).max(1);
    let cutoff = crate::clock::unix_now() + days * 86_400;
    let shops: Vec<String> = if uses_cache_store(&shopkit) {
        installed_shops(shop.as_deref()).await?
    } else {
        let mut query = db::table("shopkit_offline_tokens")
            .filter(col("refresh_expires_at").is_not_null() & col("refresh_expires_at").le(cutoff));
        if let Some(shop) = &shop {
            let shop = ShopDomain::parse(shop).map_err(|e| laravel::abort_with(422, e.to_string()))?;
            query = query.filter(col("shop_domain").eq(shop.as_str()));
        }
        query.pluck("shop_domain").await?
    };
    if shops.is_empty() {
        console.info(format!("No refresh tokens expire within {days} days."));
        return Ok(0);
    }
    let mut failures = 0;
    for domain in shops {
        let Ok(shop) = ShopDomain::parse(&domain) else { continue };
        if dry_run {
            console.line(format!("would renew {shop}"));
        } else if queue {
            RenewShopToken { shop: shop.to_string(), days }.dispatch().await?;
            console.line(format!("queued {shop}"));
        } else {
            match shopkit.tokens().renew_if_dormant(&shop, days * 86_400).await {
                Ok(true) => console.line(format!("renewed {shop}")),
                Ok(false) => console.line(format!("skipped {shop}")),
                Err(error) => {
                    failures += 1;
                    console.error(format!("{shop}: {error}"));
                }
            }
        }
    }
    Ok(u8::from(failures > 0))
}

/// Move every installed shop's per-shop webhook subscriptions to the current webhook
/// URL. Run it after the app's domain changes: shops sync on their next page load, but
/// shops that do not open the app keep getting deliveries at the old URL until then.
#[command("shopkit:sync-webhooks")]
pub async fn sync_webhooks(
    /// Only this shop.
    #[arg(long)]
    shop: Option<String>,
    /// Queue one job per shop instead of syncing now.
    #[arg(long)]
    queue: bool,
    console: &mut Console,
    shopkit: Inject<ShopKit>,
) -> laravel::Result<u8> {
    if shopkit.hooks.register_topics.is_empty() {
        console.info("No per-shop webhooks are registered (register_webhooks or SHOPKIT_WEBHOOKS).");
        return Ok(0);
    }
    let shops = installed_shops(shop.as_deref()).await?;
    if shops.is_empty() {
        console.info("No installed shops.");
        return Ok(0);
    }
    console.line(format!("Webhook URL: {}", shopkit.webhook_url()));
    let mut failures = 0;
    for domain in shops {
        let Ok(shop) = ShopDomain::parse(&domain) else { continue };
        if queue {
            SyncWebhooks { shop: shop.to_string() }.dispatch().await?;
            console.line(format!("queued {shop}"));
        } else if crate::install::register_webhooks(&shopkit, &shop).await {
            console.line(format!("synced {shop}"));
        } else {
            failures += 1;
            console.error(format!("{shop}: could not sync every topic; see the log"));
        }
    }
    Ok(u8::from(failures > 0))
}

/// Whether tokens live in the Laravel cache (`SHOPKIT_TOKEN_STORE=cache`), where they
/// cannot be queried. The token commands then go through every installed shop and let
/// the token manager skip the ones with nothing to do.
fn uses_cache_store(shopkit: &ShopKit) -> bool {
    shopkit.settings().token_store.trim() == "cache"
}

/// Installed shops from `shopkit_shops`, or just `only` when given.
async fn installed_shops(only: Option<&str>) -> laravel::Result<Vec<String>> {
    let mut query = db::table("shopkit_shops").filter(col("status").eq("installed"));
    if let Some(shop) = only {
        let shop = ShopDomain::parse(shop).map_err(|e| laravel::abort_with(422, e.to_string()))?;
        query = query.filter(col("domain").eq(shop.as_str()));
    }
    query.pluck("domain").await
}

/// `/api/<prefix>/webhooks`, the `uri` for shopify.app.toml.
fn webhook_endpoint(shopkit: &ShopKit) -> String {
    format!("/api{}", crate::routes::webhook_path(&shopkit.settings().route_prefix))
}

/// Topics registered per shop with `register_webhooks` or `SHOPKIT_WEBHOOKS`.
fn per_shop_topics(shopkit: &ShopKit) -> Vec<String> {
    shopkit.hooks.register_topics.iter().map(|subscription| subscription.topic.to_ascii_lowercase()).collect()
}

/// Topics with an `on_webhook` handler that belong in shopify.app.toml.
fn toml_topics(shopkit: &ShopKit, per_shop: &[String]) -> Vec<String> {
    let mut handled: Vec<String> = shopkit.hooks.webhooks.keys().filter(|t| !per_shop.contains(t)).cloned().collect();
    handled.sort();
    handled
}

/// What is missing from the `shopify.app.toml` and `shopify.app.*.toml` files in `dir`.
fn app_toml_warnings(dir: &std::path::Path, handled: &[String], per_shop: &[String]) -> Vec<String> {
    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok().map(|e| e.path()))
                .filter(|path| {
                    path.file_name().and_then(|n| n.to_str()).is_some_and(|name| {
                        name == "shopify.app.toml" || (name.starts_with("shopify.app.") && name.ends_with(".toml"))
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    if files.is_empty() {
        return vec![format!(
            "No shopify.app.toml in {}: Shopify sends app/uninstalled and the privacy topics only to apps \
             that subscribe there. Add the block below.",
            dir.display()
        )];
    }
    files.sort();
    files
        .iter()
        .flat_map(|path| {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("shopify.app.toml");
            match std::fs::read_to_string(path) {
                Ok(text) => check_app_toml(name, &text, handled, per_shop),
                Err(error) => vec![format!("{name}: could not read it ({error})")],
            }
        })
        .collect()
}

#[derive(serde::Deserialize, Default)]
struct AppToml {
    #[serde(default)]
    webhooks: WebhooksSection,
}

#[derive(serde::Deserialize, Default)]
struct WebhooksSection {
    #[serde(default)]
    subscriptions: Vec<SubscriptionBlock>,
}

#[derive(serde::Deserialize, Default)]
struct SubscriptionBlock {
    #[serde(default)]
    topics: Vec<String>,
    #[serde(default)]
    compliance_topics: Vec<String>,
}

/// Checks one app configuration file's webhook subscriptions.
fn check_app_toml(name: &str, text: &str, handled: &[String], per_shop: &[String]) -> Vec<String> {
    let config: AppToml = match toml::from_str(text) {
        Ok(config) => config,
        Err(error) => return vec![format!("{name}: not valid TOML ({})", error.message())],
    };
    let normalize = |t: &String| t.trim().to_ascii_lowercase();
    let subscribed: Vec<String> =
        config.webhooks.subscriptions.iter().flat_map(|s| s.topics.iter().map(normalize)).collect();
    let compliance: Vec<String> =
        config.webhooks.subscriptions.iter().flat_map(|s| s.compliance_topics.iter().map(normalize)).collect();
    let mut warnings = Vec::new();
    let uninstalled = topics::APP_UNINSTALLED.to_owned();
    if !subscribed.contains(&uninstalled) && !per_shop.contains(&uninstalled) {
        warnings.push(format!(
            "{name}: app/uninstalled is not subscribed, so uninstalls never reach the app and its tokens stay stored"
        ));
    }
    let missing: Vec<&str> = topics::COMPLIANCE.into_iter().filter(|t| !compliance.iter().any(|c| c == t)).collect();
    if !missing.is_empty() {
        warnings.push(format!("{name}: compliance_topics is missing {}", missing.join(", ")));
    }
    let unsubscribed: Vec<&str> = handled
        .iter()
        .filter(|t| !topics::COMPLIANCE.contains(&t.as_str()) && !subscribed.contains(t))
        .map(String::as_str)
        .collect();
    if !unsubscribed.is_empty() {
        warnings.push(format!(
            "{name}: no subscription for {}, which has an on_webhook handler, so it never runs",
            unsubscribed.join(", ")
        ));
    }
    warnings
}

/// Print an `on_webhook` handler and the shopify.app.toml lines for a webhook topic.
/// Writes no files: paste the output where it belongs.
#[command("shopkit:make-webhook")]
pub async fn make_webhook(
    /// The topic, such as orders/create or customers/redact.
    topic: String,
    console: &mut Console,
    shopkit: Inject<ShopKit>,
) -> laravel::Result<u8> {
    let topic = topic.trim().to_owned();
    if !is_valid_topic(&topic) {
        console.error(format!(
            "`{topic}` is not a webhook topic. Use the lowercase name, such as orders/create or \
             customer.tags_added (https://shopify.dev/docs/api/webhooks)."
        ));
        return Ok(1);
    }
    let key = if topics::COMPLIANCE.contains(&topic.as_str()) { "compliance_topics" } else { "topics" };
    console.line("// src/app.rs, on ShopKitServiceProvider::new():");
    console.line(format!(
        r#".on_webhook("{topic}", async |event| {{
    // Runs in a queued job. `event.shop` is verified; `event.payload` is the JSON body.
    // Call the Admin API with `event.admin().await?`.
    tracing::info!(shop = %event.shop, webhook_id = %event.webhook_id, "{topic}");
    Ok(())
}})"#
    ));
    console.line("");
    console.line("# shopify.app.toml, then run `shopify app deploy`:");
    console
        .line(format!("[[webhooks.subscriptions]]\n{key} = [\"{topic}\"]\nuri = \"{}\"", webhook_endpoint(&shopkit)));
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::check_app_toml;

    const FULL: &str = r#"
client_id = "abc"
[webhooks]
api_version = "2026-10"

[[webhooks.subscriptions]]
topics = ["app/uninstalled", "orders/create"]
uri = "/api/shopkit/webhooks"

[[webhooks.subscriptions]]
compliance_topics = ["customers/data_request", "customers/redact", "shop/redact"]
uri = "/api/shopkit/webhooks"
"#;

    #[test]
    fn a_complete_file_has_no_warnings() {
        assert!(check_app_toml("shopify.app.toml", FULL, &["orders/create".to_owned()], &[]).is_empty());
    }

    #[test]
    fn missing_uninstall_compliance_and_handled_topics_are_reported() {
        let text = r#"
[[webhooks.subscriptions]]
topics = ["products/update"]
uri = "/api/shopkit/webhooks"

[[webhooks.subscriptions]]
compliance_topics = ["shop/redact"]
uri = "/api/shopkit/webhooks"
"#;
        let handled = ["orders/create".to_owned(), "customers/redact".to_owned(), "products/update".to_owned()];
        let warnings = check_app_toml("shopify.app.staging.toml", text, &handled, &[]);
        assert_eq!(warnings.len(), 3, "{warnings:?}");
        assert!(warnings[0].starts_with("shopify.app.staging.toml: app/uninstalled is not subscribed"));
        assert!(warnings[1].ends_with("missing customers/data_request, customers/redact"), "{}", warnings[1]);
        assert!(warnings[2].contains("no subscription for orders/create,"), "{}", warnings[2]);
    }

    #[test]
    fn per_shop_uninstall_and_bad_toml() {
        let text = "[[webhooks.subscriptions]]\ncompliance_topics = [\"customers/data_request\", \"customers/redact\", \"shop/redact\"]\n";
        assert!(check_app_toml("a", text, &[], &["app/uninstalled".to_owned()]).is_empty());
        let empty = check_app_toml("a", "", &[], &[]);
        assert_eq!(empty.len(), 2, "{empty:?}");
        let broken = check_app_toml("a", "[webhooks", &[], &[]);
        assert!(broken[0].starts_with("a: not valid TOML"), "{broken:?}");
    }
}
