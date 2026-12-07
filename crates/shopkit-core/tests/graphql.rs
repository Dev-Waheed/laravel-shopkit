//! GraphQL client tests: pagination, typed data, bulk operations, transport retries and
//! deprecation warnings.

#![allow(clippy::unwrap_used, missing_docs)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{any, get, post};
use serde::Deserialize;
use serde_json::{Value, json};
use shopkit_core::bulk::BulkStatus;
use shopkit_core::clock::{Clock as _, ManualClock};
use shopkit_core::oauth::TokenClient;
use shopkit_core::tokens::{MemoryTokenStore, StaticTokenStore};
use shopkit_core::{AdminClient, AppConfig, GraphqlError, RestError, Secret, ShopDomain, Throttle, TokenManager};
use shopkit_testing::{FakeShopify, mint_session_token};
use url::Url;

const NOW: i64 = 1_800_000_000;
const SHOP: &str = "cool.myshopify.com";
const STATIC_TOKEN: &str = "shpat_static_do_not_log";

async fn installed() -> (FakeShopify, AdminClient) {
    let fake = FakeShopify::start().await;
    let clock = ManualClock::new(NOW);
    let manager = TokenManager::new(
        Arc::new(fake.app_config()),
        Arc::new(MemoryTokenStore::new()),
        TokenClient::default(),
        Arc::new(clock.clone()),
    );
    let token = mint_session_token(SHOP, "1", NOW, 60);
    let claims = manager.config().session_token_verifier().verify(&token, clock.now()).unwrap();
    manager.ensure_installed(&claims, &token).await.unwrap();
    let admin = AdminClient::for_established_shop(
        ShopDomain::parse(SHOP).unwrap(),
        manager,
        reqwest::Client::new(),
        Throttle::default(),
    );
    (fake, admin)
}

/// A client with a fixed token pointed at `base`, for servers we write ourselves.
fn static_client(base: &Url) -> AdminClient {
    let mut config = AppConfig::new("id", "secret", Url::parse("https://app.example").unwrap());
    config.shop_base_override = Some(base.clone());
    let shop = ShopDomain::parse(SHOP).unwrap();
    let store =
        StaticTokenStore::new(Arc::new(MemoryTokenStore::new())).with_token(shop.clone(), Secret::new(STATIC_TOKEN));
    let manager =
        TokenManager::new(Arc::new(config), Arc::new(store), TokenClient::default(), Arc::new(ManualClock::new(NOW)));
    AdminClient::for_established_shop(shop, manager, reqwest::Client::new(), Throttle::default())
}

async fn serve(app: Router) -> Url {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.ok();
    });
    Url::parse(&format!("http://{address}")).unwrap()
}

// ---------------------------------------------------------------------------------------
// Pagination
// ---------------------------------------------------------------------------------------

const PRODUCTS: &str = "query Products($after: String) {
  shop { products(first: 2, after: $after) { nodes { id } pageInfo { hasNextPage endCursor } } }
}";

fn three_pages(_: &str, body: &Value) -> Value {
    let page = |ids: &[&str], next: Option<&str>| {
        json!({ "shop": { "products": {
            "nodes": ids.iter().map(|id| json!({ "id": id })).collect::<Vec<_>>(),
            "pageInfo": { "hasNextPage": next.is_some(), "endCursor": next },
        } } })
    };
    match body["variables"]["after"].as_str() {
        None => page(&["1", "2"], Some("c1")),
        Some("c1") => page(&["3", "4"], Some("c2")),
        Some("c2") => page(&["5"], None),
        Some(other) => panic!("unexpected cursor {other}"),
    }
}

#[tokio::test]
async fn pages_follow_end_cursor_and_collect_nodes() {
    let (fake, admin) = installed().await;
    fake.respond_with(three_pages);
    let pages = admin.graphql(PRODUCTS).paginate("shop.products", 10).await.unwrap();
    let ids: Vec<_> = pages.nodes.iter().map(|n| n["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["1", "2", "3", "4", "5"]);
    assert_eq!(pages.next_cursor, None);
    assert_eq!(fake.graphql_calls(), 3);
}

#[tokio::test]
async fn page_limit_stops_and_returns_the_resume_cursor() {
    let (fake, admin) = installed().await;
    fake.respond_with(three_pages);
    let first = admin.graphql(PRODUCTS).paginate("shop.products", 2).await.unwrap();
    assert_eq!(first.nodes.len(), 4);
    assert_eq!(first.next_cursor.as_deref(), Some("c2"));
    assert_eq!(fake.graphql_calls(), 2);

    // Resume from the cursor with the caller's other variables kept.
    let rest = admin
        .graphql(PRODUCTS)
        .variables(json!({ "after": first.next_cursor, "extra": 1 }))
        .paginate("shop.products", 2)
        .await
        .unwrap();
    assert_eq!(rest.nodes, vec![json!({ "id": "5" })]);
    assert_eq!(fake.last_variables().unwrap()["extra"], 1);
}

#[tokio::test]
async fn edges_are_read_when_nodes_are_absent_and_bad_paths_fail() {
    let (fake, admin) = installed().await;
    fake.respond_with(|_, _| {
        json!({ "orders": {
            "edges": [{ "node": { "id": "o1" } }, { "node": { "id": "o2" } }],
            "pageInfo": { "hasNextPage": false, "endCursor": "x" },
        } })
    });
    let pages = admin.graphql("query($after: String) { orders(first: 2, after: $after) { edges { node { id } } pageInfo { hasNextPage endCursor } } }").paginate("orders", 5).await.unwrap();
    assert_eq!(pages.nodes, vec![json!({ "id": "o1" }), json!({ "id": "o2" })]);
    assert!(matches!(admin.graphql("{ x }").paginate("ordrs", 5).await, Err(GraphqlError::BadResponse)));
}

// ---------------------------------------------------------------------------------------
// Typed data
// ---------------------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct ShopData {
    shop: ShopFields,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ShopFields {
    myshopify_domain: String,
}

#[tokio::test]
async fn data_deserializes_into_caller_types() {
    let (_fake, admin) = installed().await;
    let data: ShopData = admin.graphql("{ shop { myshopifyDomain } }").send_as().await.unwrap();
    assert_eq!(data.shop.myshopify_domain, SHOP);

    let response = admin.graphql("{ shop { myshopifyDomain } }").send().await.unwrap();
    assert_eq!(response.data_as::<ShopData>().unwrap().shop.myshopify_domain, SHOP);

    #[derive(Debug, Deserialize)]
    #[allow(dead_code)]
    struct Wrong {
        product: Value,
    }
    let error = admin.graphql("{ shop { myshopifyDomain } }").send_as::<Wrong>().await.unwrap_err();
    assert!(matches!(&error, GraphqlError::Decode(message) if message.contains("product")), "{error}");
}

// ---------------------------------------------------------------------------------------
// Bulk operations
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn bulk_status_reports_both_urls() {
    let (fake, admin) = installed().await;
    fake.respond_with(|_, body| {
        assert_eq!(body["variables"]["id"], "gid://shopify/BulkOperation/1");
        json!({ "node": {
            "id": "gid://shopify/BulkOperation/1", "status": "FAILED", "errorCode": "TIMEOUT",
            "objectCount": "12", "fileSize": "2048", "url": null,
            "partialDataUrl": "https://storage.example/partial.jsonl",
            "createdAt": "2026-12-01T00:00:00Z", "completedAt": "2026-12-01T01:00:00Z",
        } })
    });
    let operation = admin.bulk_operation("gid://shopify/BulkOperation/1").await.unwrap().unwrap();
    assert_eq!(operation.status, BulkStatus::Failed);
    assert!(operation.status.is_finished());
    assert_eq!(operation.error_code.as_deref(), Some("TIMEOUT"));
    assert_eq!(operation.object_count, Some(12));
    assert_eq!(operation.file_size, Some(2048));
    assert_eq!(operation.url, None);
    assert_eq!(operation.partial_data_url.as_deref(), Some("https://storage.example/partial.jsonl"));

    fake.respond_with(|_, _| json!({ "node": null }));
    assert!(admin.bulk_operation("gid://shopify/BulkOperation/9").await.unwrap().is_none());
}

#[tokio::test]
async fn bulk_wait_polls_until_finished() {
    let (fake, admin) = installed().await;
    let polls = Arc::new(Mutex::new(0));
    let counter = polls.clone();
    fake.respond_with(move |_, _| {
        let mut n = counter.lock().unwrap();
        *n += 1;
        let status = if *n < 3 { "RUNNING" } else { "COMPLETED" };
        json!({ "node": { "id": "gid://shopify/BulkOperation/1", "status": status, "url": "https://storage.example/r.jsonl" } })
    });
    let done = admin
        .wait_for_bulk_operation("gid://shopify/BulkOperation/1", Duration::from_millis(10), Duration::from_secs(5))
        .await
        .unwrap();
    assert_eq!(done.status, BulkStatus::Completed);
    assert_eq!(*polls.lock().unwrap(), 3);

    // A timeout returns the last state seen instead of waiting forever.
    fake.respond_with(|_, _| json!({ "node": { "id": "gid://shopify/BulkOperation/2", "status": "RUNNING" } }));
    let running = admin
        .wait_for_bulk_operation("gid://shopify/BulkOperation/2", Duration::from_millis(10), Duration::from_millis(50))
        .await
        .unwrap();
    assert_eq!(running.status, BulkStatus::Running);
}

#[tokio::test]
async fn bulk_cancel_returns_the_new_status() {
    let (fake, admin) = installed().await;
    fake.respond_with(|_, body| {
        assert!(body["query"].as_str().unwrap().contains("bulkOperationCancel"));
        assert_eq!(body["variables"]["id"], "gid://shopify/BulkOperation/3");
        json!({ "bulkOperationCancel": { "bulkOperation": { "status": "CANCELING" }, "userErrors": [] } })
    });
    assert_eq!(admin.cancel_bulk_operation("gid://shopify/BulkOperation/3").await.unwrap(), BulkStatus::Canceling);

    fake.respond_with(|_, _| {
        json!({ "bulkOperationCancel": { "bulkOperation": null, "userErrors": [{ "field": null, "message": "already done" }] } })
    });
    assert!(matches!(admin.cancel_bulk_operation("gid://shopify/BulkOperation/3").await, Err(GraphqlError::Errors(_))));
}

#[derive(Default)]
struct Upload {
    content_type: String,
    token_header: Option<String>,
    body: String,
}

#[tokio::test]
async fn bulk_mutation_uploads_variables_then_runs() {
    let uploaded: Arc<Mutex<Upload>> = Arc::default();
    let sink = uploaded.clone();
    let storage = serve(Router::new().route(
        "/upload",
        post(move |headers: HeaderMap, body: axum::body::Bytes| {
            let sink = sink.clone();
            async move {
                *sink.lock().unwrap() = Upload {
                    content_type: headers["content-type"].to_str().unwrap().to_owned(),
                    token_header: headers.get("x-shopify-access-token").map(|v| v.to_str().unwrap().to_owned()),
                    body: String::from_utf8(body.to_vec()).unwrap(),
                };
                StatusCode::CREATED
            }
        }),
    ))
    .await;

    let (fake, admin) = installed().await;
    let upload_url = storage.join("/upload").unwrap().to_string();
    let run_variables: Arc<Mutex<Option<Value>>> = Arc::default();
    let seen = run_variables.clone();
    fake.respond_with(move |_, body| {
        let query = body["query"].as_str().unwrap();
        if query.contains("stagedUploadsCreate") {
            let input = &body["variables"]["input"][0];
            assert_eq!(input["resource"], "BULK_MUTATION_VARIABLES");
            assert_eq!(input["mimeType"], "text/jsonl");
            assert_eq!(input["httpMethod"], "POST");
            json!({ "stagedUploadsCreate": { "userErrors": [], "stagedTargets": [{
                "url": upload_url, "resourceUrl": null,
                "parameters": [
                    { "name": "key", "value": "tmp/1/bulk/vars.jsonl" },
                    { "name": "policy", "value": "abc" },
                ],
            }] } })
        } else {
            assert!(query.contains("bulkOperationRunMutation"));
            *seen.lock().unwrap() = Some(body["variables"].clone());
            json!({ "bulkOperationRunMutation": {
                "bulkOperation": { "id": "gid://shopify/BulkOperation/7", "status": "CREATED" }, "userErrors": [] } })
        }
    });

    let mutation = "mutation Call($input: ProductSetInput!) { productSet(input: $input) { product { id } userErrors { message } } }";
    let lines = [json!({ "input": { "title": "Mug" } }), json!({ "input": { "title": "Cup\nwith newline" } })];
    let id = admin.start_bulk_mutation(mutation, &lines).await.unwrap();
    assert_eq!(id, "gid://shopify/BulkOperation/7");

    let upload = uploaded.lock().unwrap();
    assert!(upload.content_type.starts_with("multipart/form-data; boundary="));
    assert_eq!(upload.token_header, None, "the access token never goes to the upload target");
    let key = upload.body.find("name=\"key\"\r\n\r\ntmp/1/bulk/vars.jsonl\r\n").expect("key field");
    let policy = upload.body.find("name=\"policy\"\r\n\r\nabc\r\n").expect("policy field");
    let file = upload.body.find("name=\"file\"").expect("file field");
    assert!(key < policy && policy < file, "parameters first, in order, then the file");
    assert!(upload.body.contains("{\"input\":{\"title\":\"Mug\"}}\n{\"input\":{\"title\":\"Cup\\nwith newline\"}}\n"));

    let vars = run_variables.lock().unwrap().clone().unwrap();
    assert_eq!(vars["mutation"], mutation);
    assert_eq!(vars["stagedUploadPath"], "tmp/1/bulk/vars.jsonl");
}

#[tokio::test]
async fn bulk_mutation_surfaces_staged_upload_errors() {
    let (fake, admin) = installed().await;
    fake.respond_with(|_, _| {
        json!({ "stagedUploadsCreate": { "stagedTargets": [], "userErrors": [{ "field": ["input"], "message": "bad" }] } })
    });
    let error = admin.start_bulk_mutation("mutation { x }", &[json!({})]).await.unwrap_err();
    assert!(matches!(error, GraphqlError::Errors(_)));
}

#[tokio::test]
async fn bulk_mutation_stops_when_the_upload_fails() {
    let storage = serve(Router::new().route("/upload", post(|| async { StatusCode::FORBIDDEN }))).await;
    let (fake, admin) = installed().await;
    let upload_url = storage.join("/upload").unwrap().to_string();
    fake.respond_with(move |_, body| {
        assert!(
            !body["query"].as_str().unwrap().contains("bulkOperationRunMutation"),
            "must not run after a failed upload"
        );
        json!({ "stagedUploadsCreate": { "userErrors": [], "stagedTargets": [{
            "url": upload_url, "parameters": [{ "name": "key", "value": "tmp/k" }] }] } })
    });
    let error = admin.start_bulk_mutation("mutation { x }", &[json!({})]).await.unwrap_err();
    assert!(matches!(error, GraphqlError::Http(403)), "{error}");
    assert_eq!(fake.graphql_calls(), 1);
}

#[tokio::test]
async fn bulk_results_stream_line_by_line() {
    let body = concat!(
        "{\"id\":\"gid://shopify/Product/1\",\"title\":\"Mug\"}\n",
        "{\"id\":\"gid://shopify/ProductVariant/11\",\"__parentId\":\"gid://shopify/Product/1\"}\n",
        "\n",
        "{\"id\":\"gid://shopify/Product/2\",\"title\":\"Cup\"}",
    );
    let seen_token: Arc<Mutex<Option<String>>> = Arc::default();
    let sink = seen_token.clone();
    let storage = serve(
        Router::new()
            .route(
                "/result.jsonl",
                get(move |headers: HeaderMap| {
                    let sink = sink.clone();
                    async move {
                        *sink.lock().unwrap() =
                            headers.get("x-shopify-access-token").map(|v| v.to_str().unwrap().to_owned());
                        body
                    }
                }),
            )
            .route("/broken.jsonl", get(|| async { "{\"id\":1}\nnot json\n" }))
            .route("/gone.jsonl", get(|| async { StatusCode::FORBIDDEN })),
    )
    .await;

    let (_fake, admin) = installed().await;
    let mut lines = admin.bulk_results(storage.join("/result.jsonl").unwrap().as_str()).await.unwrap();
    let mut rows = Vec::new();
    while let Some(row) = lines.next().await.unwrap() {
        rows.push(row);
    }
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[1]["__parentId"], "gid://shopify/Product/1");
    assert_eq!(rows[2]["title"], "Cup");
    assert_eq!(*seen_token.lock().unwrap(), None);

    let mut broken = admin.bulk_results(storage.join("/broken.jsonl").unwrap().as_str()).await.unwrap();
    assert_eq!(broken.next().await.unwrap().unwrap()["id"], 1);
    assert!(matches!(broken.next().await, Err(GraphqlError::Decode(_))));

    assert!(matches!(
        admin.bulk_results(storage.join("/gone.jsonl").unwrap().as_str()).await,
        Err(GraphqlError::Http(403))
    ));
}

#[tokio::test]
async fn bulk_urls_must_be_https_outside_tests() {
    let shop = ShopDomain::parse(SHOP).unwrap();
    let config = AppConfig::new("id", "secret", Url::parse("https://app.example").unwrap());
    let store = StaticTokenStore::new(Arc::new(MemoryTokenStore::new())).with_token(shop.clone(), Secret::new("t"));
    let manager =
        TokenManager::new(Arc::new(config), Arc::new(store), TokenClient::default(), Arc::new(ManualClock::new(NOW)));
    let admin = AdminClient::for_established_shop(shop, manager, reqwest::Client::new(), Throttle::default());
    assert!(matches!(admin.bulk_results("http://storage.example/r.jsonl").await, Err(GraphqlError::Transport(_))));
    assert!(matches!(admin.bulk_results("file:///etc/passwd").await, Err(GraphqlError::Transport(_))));
}

// ---------------------------------------------------------------------------------------
// Transport retries
// ---------------------------------------------------------------------------------------

fn admin_api() -> Router {
    Router::new()
        .route("/admin/api/{version}/graphql.json", post(|| async { axum::Json(json!({ "data": { "ok": true } })) }))
        .route("/admin/api/{version}/{*path}", any(|| async { axum::Json(json!({ "shop": { "name": "Cool" } })) }))
}

/// A local port that refuses connections now and starts serving `app` after `delay`.
async fn comes_up_after(delay: Duration, app: Router) -> Url {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    tokio::spawn(async move {
        tokio::time::sleep(delay).await;
        let listener = tokio::net::TcpListener::bind(address).await.unwrap();
        axum::serve(listener, app).await.ok();
    });
    Url::parse(&format!("http://{address}")).unwrap()
}

#[tokio::test]
async fn queries_retry_when_shopify_was_unreachable() {
    let base = comes_up_after(Duration::from_millis(80), admin_api()).await;
    let admin = static_client(&base);
    let response = admin.graphql("query { shop { id } }").send().await.unwrap();
    assert_eq!(response.data["ok"], true);
}

#[tokio::test]
async fn mutations_do_not_retry_unless_asked() {
    let base = comes_up_after(Duration::from_millis(80), admin_api()).await;
    let admin = static_client(&base);
    let mutation = "# a comment that says query\nmutation Save { productUpdate(input: {}) { userErrors { message } } }";
    assert!(matches!(admin.graphql(mutation).send().await, Err(GraphqlError::Transport(_))));

    let response = admin.graphql(mutation).retry_transport_errors(true).send().await.unwrap();
    assert_eq!(response.data["ok"], true);
}

#[tokio::test]
async fn rest_get_retries_but_writes_do_not() {
    let base = comes_up_after(Duration::from_millis(80), admin_api()).await;
    let admin = static_client(&base);
    assert!(matches!(admin.rest().post("products", json!({})).await, Err(RestError::Transport(_))));
    assert_eq!(admin.rest().shop().await.unwrap()["name"], "Cool");
}

// ---------------------------------------------------------------------------------------
// Deprecation warnings
// ---------------------------------------------------------------------------------------

#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<String>>>);

struct Fields(String);

impl tracing::field::Visit for Fields {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        self.0.push_str(&format!("{}={:?} ", field.name(), value));
    }
}

impl tracing::Subscriber for Captured {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        let mut fields = Fields(String::new());
        event.record(&mut fields);
        if fields.0.contains("deprecated") {
            self.0.lock().unwrap().push(fields.0);
        }
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

fn deprecated_api(reason: &'static str) -> Router {
    let headers = move || {
        [("x-shopify-api-deprecated-reason", reason), ("x-shopify-api-version", "2026-10")]
            .into_iter()
            .collect::<Vec<_>>()
    };
    let rest_headers = headers;
    Router::new()
        .route(
            "/admin/api/{version}/graphql.json",
            post(move || async move {
                let mut response = axum::Json(json!({ "data": { "ok": true } })).into_response();
                for (name, value) in headers() {
                    response.headers_mut().insert(name, value.parse().unwrap());
                }
                response
            }),
        )
        .route(
            "/admin/api/{version}/{*path}",
            any(move || async move {
                let mut response = axum::Json(json!({ "shop": {} })).into_response();
                for (name, value) in rest_headers() {
                    response.headers_mut().insert(name, value.parse().unwrap());
                }
                response
            }),
        )
}

#[tokio::test]
async fn deprecation_reasons_are_warned_once_without_the_token() {
    let captured = Captured::default();
    let _guard = tracing::subscriber::set_default(captured.clone());

    let base = serve(deprecated_api("Shop.products is deprecated (graphql-test)")).await;
    let admin = static_client(&base);
    for _ in 0..3 {
        admin.graphql("{ shop { products(first: 1) { nodes { id } } } }").send().await.unwrap();
    }
    let rest_base = serve(deprecated_api("https://shopify.dev/api/usage/versioning (rest-test)")).await;
    let rest_admin = static_client(&rest_base);
    for _ in 0..3 {
        rest_admin.rest().shop().await.unwrap();
    }

    let lines = captured.0.lock().unwrap().clone();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines[0].contains("graphql-test") && lines[0].contains("2026-10"), "{lines:?}");
    assert!(lines[1].contains("rest-test"), "{lines:?}");
    assert!(lines.iter().all(|line| !line.contains(STATIC_TOKEN)));
}
