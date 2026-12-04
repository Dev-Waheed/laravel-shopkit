# Installation

This guide takes you from an empty Laravel Rust application to an app installed on a Shopify development store.

## Before you start

- Rust 1.99 or newer and the Laravel installer (`laravel new app --rust`).
- A Shopify Partner account and a development store.
- [Shopify CLI](https://shopify.dev/docs/api/shopify-cli) for running the app locally with a tunnel.

## 1. Create the app

```shell
laravel new my-app --rust
cd my-app
cargo add laravel-shopkit
```

ShopKit needs a database driver. A new Laravel Rust app already enables one; if yours does not, enable `database-sqlite`, `database-postgres` or `database-mysql` on `laravel-rust`.

Optional features:

| Feature | Enables |
| --- | --- |
| `legacy-billing` | The Billing API flows: plans, subscribe and return routes. Not needed with Shopify App Pricing. |

```shell
cargo add laravel-shopkit --features legacy-billing
```

## 2. Register the provider

In `src/app.rs`:

```rust
use laravel::Application;
use shopkit::ShopKitServiceProvider;

pub fn configure() -> laravel::foundation::ApplicationBuilder {
    Application::configure()
        .with_providers(|providers| {
            providers.add(ShopKitServiceProvider::new());
        })
        // ...your routes and other settings
}
```

The provider registers ShopKit's configuration, migrations, routes, middleware, queued jobs and commands.

## 3. Create the Shopify app

Link a Shopify app to your project:

```shell
shopify app config link
```

This writes `shopify.app.toml`. Copy the client ID and secret into `.env`:

```dotenv
SHOPIFY_API_KEY=your-client-id
SHOPIFY_API_SECRET=your-client-secret
SHOPIFY_APP_URL=https://your-tunnel-or-domain.example
SHOPIFY_APP_HANDLE=your-app-handle
```

Keep `APP_KEY` stable: ShopKit encrypts tokens with it.

## 4. Run the migrations

```shell
cargo run -- migrate
```

This creates five tables, all prefixed `shopkit_`. See [Database tables](Database).

## 5. Wire up `shopify.app.toml`

```shell
cargo run -- shopkit:doctor
```

`shopkit:doctor` checks your settings and prints a webhook section like this:

```toml
[webhooks]
api_version = "2026-10"

[[webhooks.subscriptions]]
topics = ["app/uninstalled", "app/scopes_update"]
uri = "https://your-app.example/api/shopkit/webhooks"

[[webhooks.subscriptions]]
compliance_topics = ["customers/data_request", "customers/redact", "shop/redact"]
uri = "https://your-app.example/api/shopkit/webhooks"
```

Paste it into `shopify.app.toml`, set your `[access_scopes]`, and keep `embedded = true` for an embedded app.

## 6. Add your routes

```rust
// src/routes/web.rs
route.get("/", app_home);

// src/routes/api.rs (served under /api)
route.get("/products", products);
```

```rust
use laravel::prelude::*;
use shopkit::{EmbeddedPage, VerifiedShop};

pub async fn app_home(page: EmbeddedPage) -> Html<String> {
    Html(render_shell(page.shop.shop())) // see docs/frontend.md
}

pub async fn products(shop: VerifiedShop) -> laravel::Result<Json<serde_json::Value>> {
    let response = shop.admin().graphql("{ products(first: 10) { nodes { title } } }").send().await
        .map_err(|e| laravel::abort_with(502, e.to_string()))?;
    Ok(Json(response.data))
}
```

## 7. Run it

```shell
shopify app dev
```

Open the preview link, install the app on your development store, and the admin loads your page. The first load runs a token exchange and stores an expiring offline token for the shop.

## Next steps

- Handle the [webhooks](Webhooks) your app needs, including the three privacy topics.
- Add a [plan gate](Billing) if your app is paid.
- Read the [deployment checklist](Deployment) before going live.

---
<sub>This page is generated from [`docs/installation.md`](https://github.com/Dev-Waheed/laravel-shopkit/blob/main/docs/installation.md). Edit it there.</sub>
