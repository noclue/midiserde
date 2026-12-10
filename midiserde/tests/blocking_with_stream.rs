//! ureq and reqwest against a peer that is not midiserde's helper on both sides.
//!
//! The hyper server and the reqwest client need the `stream` feature, so this
//! binary is separate from `blocking_roundtrip`, which does not.
#![cfg(all(
    feature = "ureq",
    feature = "tiny_http",
    feature = "macros",
    feature = "stream"
))]

use std::thread;

use midiserde::blocking::tiny_http::{respond_json, Framing};
use midiserde::blocking::ureq::RequestBuilderExt;
use midiserde::json;
use midiserde::{Deserialize, Serialize};

#[path = "support/hyper_server.rs"]
mod hyper_server;

#[derive(Serialize, Deserialize)]
struct Item {
    id: u32,
    name: String,
}

fn sample() -> Item {
    Item {
        id: 7,
        name: "ada".into(),
    }
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder().build().into()
}

#[test]
fn ureq_posts_json_to_a_hyper_server() {
    let (addr_tx, addr_rx) = std::sync::mpsc::channel();
    let (body_tx, body_rx) = std::sync::mpsc::channel();
    let server = thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(hyper_server::hyper_server(addr_tx, body_tx));
    });
    let addr = addr_rx
        .recv_timeout(std::time::Duration::from_secs(2))
        .unwrap();
    let url = format!("http://{addr}/");
    let expected = json::to_string(&sample());
    let http = agent();
    http.post(&url).send_json_stream(&sample()).unwrap();
    let chunked = body_rx
        .recv_timeout(std::time::Duration::from_secs(2))
        .unwrap();
    assert_eq!(chunked, expected.as_bytes());
    http.post(&url).send_json_stream_sized(&sample()).unwrap();
    let sized = body_rx
        .recv_timeout(std::time::Duration::from_secs(2))
        .unwrap();
    assert_eq!(sized, expected.as_bytes());
    drop(server);
}

#[test]
fn reqwest_reads_a_tiny_http_json_response() {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let addr = server.server_addr().to_ip().unwrap();
    let expected = json::to_string(&sample());
    let handle = thread::spawn(move || {
        let request = server.recv().expect("request");
        respond_json(request, 200u16, &sample(), Framing::Sized).unwrap();
    });
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let body = runtime.block_on(async move {
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(std::time::Duration::from_secs(5))
            .build()
            .unwrap();
        client
            .get(format!("http://{addr}/"))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap()
    });
    assert_eq!(body, expected);
    handle.join().unwrap();
}
