//! ureq client to a tiny_http server, both using midiserde, with both framings.
//!
//! The hyper and reqwest peers live in `blocking_with_stream`, because they
//! need the `stream` feature.
#![cfg(all(feature = "ureq", feature = "tiny_http", feature = "macros"))]

use std::thread;

use midiserde::blocking::tiny_http::{respond_json, Framing};
use midiserde::blocking::ureq::RequestBuilderExt;
use midiserde::json;
use midiserde::{Deserialize, Serialize};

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
fn ureq_and_tiny_http_round_trip_both_framings() {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let addr = server.server_addr().to_ip().unwrap();
    let expected = json::to_string(&sample());
    let handle = thread::spawn(move || {
        for framing in [Framing::Chunked, Framing::Sized] {
            let request = server.recv().expect("request");
            respond_json(request, 200u16, &sample(), framing).unwrap();
        }
    });
    let url = format!("http://{addr}/");
    let http = agent();
    for sized in [false, true] {
        let mut response = if sized {
            http.post(&url).send_json_stream_sized(&sample()).unwrap()
        } else {
            http.post(&url).send_json_stream(&sample()).unwrap()
        };
        let body = response.body_mut().read_to_string().unwrap();
        assert_eq!(body, expected);
        let parsed: Item = json::from_str(&body).unwrap();
        assert_eq!(parsed.id, 7);
        assert_eq!(parsed.name, "ada");
    }
    handle.join().unwrap();
}
