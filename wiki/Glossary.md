# Glossary

| Term | Meaning |
| --- | --- |
| **Access scope** | A permission your app asks for, such as `read_products`. Set in `shopify.app.toml`. |
| **Admin API** | Shopify's API for store data. GraphQL (current) and REST (legacy). |
| **App Bridge** | Shopify's JavaScript library for embedded apps: session tokens, title bar, navigation, toasts, modals. |
| **App embed / app block** | Parts of a theme app extension that merchants turn on or place in the theme editor. |
| **App proxy** | A path on the store's domain (such as `/apps/reviews`) that Shopify forwards to your app with a signature. |
| **Bounce page** | A page that loads App Bridge to get a fresh session token, then reloads your page with it. |
| **Client ID / client secret** | Your app's credentials (also called API key and API secret key). |
| **Compliance (privacy) webhooks** | `customers/data_request`, `customers/redact` and `shop/redact`, mandatory for public apps. |
| **Custom app** | An app for a single store. Its admin-created token is fixed. |
| **Embedded app** | An app that loads inside the Shopify admin. |
| **Expiring offline token** | An app-level access token that lasts about an hour, renewed with a refresh token that lasts about 90 days. |
| **Extension token** | A session token from a checkout, customer account or POS UI extension. |
| **Grandfathered shop** | A shop that may use the app without a plan. |
| **ID token / session token** | A short-lived JWT Shopify signs with your client secret, naming the shop and user. |
| **Legacy token** | A non-expiring offline token from before expiring tokens. |
| **Managed installation** | Shopify handles install consent using `shopify.app.toml` scopes; your app then uses token exchange. |
| **Offline token** | An app-level token for background work, not tied to a staff member. |
| **Online token** | A user-level token tied to one staff member, lasting about a day. |
| **Receipt** | ShopKit's record of a webhook delivery, used to drop repeats. |
| **Shopify App Pricing** | Plans defined in the Partner Dashboard and charged by Shopify (formerly Managed Pricing). |
| **Token exchange** | Swapping a session token for an access token. |
| **Web pixel** | An extension that receives customer events on the storefront and checkout. |

---
<sub>This page is generated from [`docs/glossary.md`](https://github.com/Dev-Waheed/laravel-shopkit/blob/main/docs/glossary.md). Edit it there.</sub>
