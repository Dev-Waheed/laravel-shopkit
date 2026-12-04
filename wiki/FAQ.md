# FAQ

### Is ShopKit made by Shopify or Laravel?

No. It is an independent open-source project. It is built from Shopify's public documentation and works with Laravel Rust.

### Is it a port of laravel-shopify?

No. laravel-shopify inspired the feature list, but ShopKit is written from shopify.dev under a documented [clean-room process](https://github.com/Dev-Waheed/laravel-shopkit/blob/main/CLEANROOM.md) and contains no code from it. If you build with Laravel PHP, laravel-shopify is the right choice.

### Do I need Laravel Rust?

For `laravel-shopkit`, yes. For another Rust framework, use `shopkit-core`; see [Using shopkit-core without Laravel](Using-shopkit-core-without-Laravel).

### Embedded or non-embedded?

Embedded is Shopify's recommended experience and ShopKit's default (`EmbeddedPage`, `VerifiedShop`, token exchange). Non-embedded apps use the [install routes](Authentication#install-routes-authorization-code-grant).

### Do I still need OAuth routes with managed installation?

No. With managed installation, Shopify handles consent and ShopKit exchanges the session token for an offline token on the first load. The install routes are for non-embedded apps and install links from outside the admin.

### Why are my tokens expiring every hour?

That is how Shopify's expiring offline tokens work. ShopKit refreshes them for you. See [Tokens](Tokens).

### What happens to shops I installed before expiring tokens?

Their legacy tokens are migrated on first use (or by `shopkit:migrate-tokens`). Nothing for merchants to do.

### Should I use GraphQL or REST?

GraphQL. Shopify treats REST as legacy, and new public apps must use GraphQL. The REST client is there for existing endpoints.

### App Pricing or the Billing API?

Shopify App Pricing for new apps: plans live in the Partner Dashboard and ShopKit only checks them. The Billing API (`legacy-billing`) is for apps that already use it or need app-defined charges.

### Can one deployment serve several custom apps?

Yes: `SHOPKIT_SHOP_APPS` gives each store its own credentials. See [Authentication](Authentication#several-custom-apps-on-one-codebase).

### Does it work with checkout, POS and other extensions?

Yes. Admin UI extensions use `VerifiedShop`; checkout, customer account and POS extensions use `ExtensionRequest`; CORS is handled. Theme app extensions, web pixels, Flow and Functions have helpers. See [Extensions](Extensions).

### How do I run it on several servers?

As is. Token refreshes and webhook deduplication are safe across servers; see [Deployment](Deployment#several-servers).

### Can I test without a real store?

Yes, with `FakeShopify`; see [Testing](Testing). Do one pass on a development store before you launch.

### Which database?

PostgreSQL, MySQL/MariaDB or SQLite, whatever your Laravel Rust app uses.

### How stable is the API?

`0.x` follows Laravel Rust's beta, so minor versions may break things. See [Upgrading](Upgrading).

---
<sub>This page is generated from [`docs/faq.md`](https://github.com/Dev-Waheed/laravel-shopkit/blob/main/docs/faq.md). Edit it there.</sub>
