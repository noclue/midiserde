//! Serve a large JSON catalog with `midiserde::stream`.
//!
//! A real client normally keeps reqwest's default features, including TLS.
//! This example turns them off because it only talks to `127.0.0.1`.
//!
//! Run: `cargo run -p midiserde_examples --example stream_axum`

use std::sync::Arc;

use axum::extract::State;
use axum::routing::get;
use axum::Router;
use midiserde::stream::BodySerializer;
use midiserde::{json, Deserialize, Serialize, Shared};

#[derive(Serialize, Deserialize)]
struct Product {
    id: u32,
    price: u32,
}

// ANCHOR: handler
/// Cheap to clone: the serializer shares its settings and worker threads.
#[derive(Clone)]
struct App {
    catalog: Arc<Vec<Product>>,
    ser: BodySerializer,
}

async fn products(State(app): State<App>) -> impl axum::response::IntoResponse {
    (
        [(axum::http::header::CONTENT_TYPE, "application/json")],
        axum::body::Body::new(app.ser.to_body(Shared(Arc::clone(&app.catalog)))),
    )
}

async fn products_sized(State(app): State<App>) -> impl axum::response::IntoResponse {
    (
        [(axum::http::header::CONTENT_TYPE, "application/json")],
        axum::body::Body::new(app.ser.to_sized_body(Shared(Arc::clone(&app.catalog)))),
    )
}
// ANCHOR_END: handler

#[tokio::main]
async fn main() {
    let catalog = Arc::new(
        (0..100_000)
            .map(|id| Product { id, price: id % 50 })
            .collect::<Vec<_>>(),
    );
    let app = App {
        catalog,
        ser: BodySerializer::new(),
    };

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router = Router::new()
        .route("/products", get(products))
        .route("/products/sized", get(products_sized))
        .with_state(app);
    tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(60))
        .build()
        .unwrap();
    for path in ["/products", "/products/sized"] {
        let url = format!("http://{addr}{path}");
        let response = client.get(&url).send().await.unwrap();
        let status = response.status();
        let encoding = response.headers().get("transfer-encoding").cloned();
        let length = response.headers().get("content-length").cloned();
        let bytes = response.bytes().await.unwrap();
        let parsed: Vec<Product> = json::from_str(std::str::from_utf8(&bytes).unwrap()).unwrap();
        println!(
            "{path} status={status} transfer-encoding={} content-length={} bytes={} entries={}",
            encoding
                .as_ref()
                .map(|v| v.to_str().unwrap())
                .unwrap_or("none"),
            length
                .as_ref()
                .map(|v| v.to_str().unwrap())
                .unwrap_or("none"),
            bytes.len(),
            parsed.len(),
        );
        assert_eq!(parsed.len(), 100_000);
    }

    let mut downloads = tokio::task::JoinSet::new();
    for _ in 0..10 {
        let client = client.clone();
        let url = format!("http://{addr}/products");
        downloads.spawn(async move {
            client
                .get(url)
                .send()
                .await
                .unwrap()
                .bytes()
                .await
                .unwrap()
                .len()
        });
    }
    let mut sizes = Vec::new();
    while let Some(size) = downloads.join_next().await {
        sizes.push(size.unwrap());
    }
    assert!(sizes.len() == 10 && sizes.iter().all(|n| *n == sizes[0]));
    println!("10 concurrent downloads completed, each {} bytes", sizes[0]);
}
