//! Upload a large JSON body with `midiserde::stream`.
//!
//! A real client normally keeps reqwest's default features, including TLS.
//! This example turns them off because it only talks to `127.0.0.1`.
//!
//! Run: `cargo run -p midiserde_examples --example stream_reqwest`

use std::sync::Arc;
use std::time::Duration;

use axum::extract::Request;
use axum::routing::post;
use axum::Router;
use midiserde::stream::{BodySerializer, JsonBody};
use midiserde::{json, Deserialize, Serialize, Shared};

#[derive(Serialize, Deserialize)]
struct Event {
    id: u32,
}

fn events() -> Vec<Event> {
    (0..200_000).map(|id| Event { id }).collect()
}

// The receiver buffers the body only to keep this example short.
async fn ingest(request: Request) -> String {
    let bytes = axum::body::to_bytes(request.into_body(), usize::MAX)
        .await
        .unwrap();
    let events: Vec<Event> = json::from_str(std::str::from_utf8(&bytes).unwrap()).unwrap();
    events.len().to_string()
}

#[tokio::main]
async fn main() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router = Router::new().route("/ingest", post(ingest));
    tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });

    let events = Arc::new(events());
    // The library sets no timeouts, so the application does.
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .unwrap();

    // ANCHOR: serializer
    let ser = BodySerializer::builder().buffer_size(64 * 1024).build();
    // ANCHOR_END: serializer

    let url = format!("http://{addr}/ingest");
    uploads(&client, &url, &ser, &events).await;
}

// ANCHOR: upload
async fn upload(client: &reqwest::Client, url: &str, body: JsonBody) -> String {
    client
        .post(url)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(reqwest::Body::wrap(body))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap()
}

async fn uploads(
    client: &reqwest::Client,
    url: &str,
    ser: &BodySerializer,
    events: &Arc<Vec<Event>>,
) {
    let chunked = upload(client, url, ser.to_body(Shared(Arc::clone(events)))).await;
    let sized = upload(client, url, ser.to_sized_body(Shared(Arc::clone(events)))).await;
    let (a, b, c, d) = tokio::join!(
        upload(client, url, ser.clone().to_body(Shared(Arc::clone(events)))),
        upload(client, url, ser.clone().to_body(Shared(Arc::clone(events)))),
        upload(client, url, ser.clone().to_body(Shared(Arc::clone(events)))),
        upload(client, url, ser.to_body(Shared(Arc::clone(events)))),
    );
    println!("chunked count={chunked}");
    println!("sized count={sized}");
    println!("concurrent counts={a} {b} {c} {d}");
    for count in [chunked, sized, a, b, c, d] {
        assert_eq!(count, "200000");
    }
}
// ANCHOR_END: upload
