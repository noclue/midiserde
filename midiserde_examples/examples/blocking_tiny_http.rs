//! Serve JSON with `midiserde::blocking::tiny_http`.
//!
//! Run: `cargo run -p midiserde_examples --example blocking_tiny_http`

use std::io::{Read, Write};
use std::net::TcpStream;
use std::thread;

use midiserde::blocking::tiny_http::{respond_json, Framing};
use midiserde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
struct Item {
    id: u32,
    name: String,
}

fn catalog() -> Vec<Item> {
    (0..3)
        .map(|id| Item {
            id,
            name: format!("item-{id}"),
        })
        .collect()
}

fn main() {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let addr = server.server_addr().to_ip().unwrap();
    let items = catalog();
    let handle = thread::spawn(move || {
        // ANCHOR: respond
        for framing in [Framing::Chunked, Framing::Sized] {
            let request = server.recv().unwrap();
            respond_json(request, 200, &items, framing).unwrap();
        }
        // ANCHOR_END: respond
    });

    for path in ["chunked", "sized"] {
        println!("{}", fetch(addr, path));
    }
    handle.join().unwrap();
}

fn fetch(addr: std::net::SocketAddr, path: &str) -> String {
    let mut stream = TcpStream::connect(addr).unwrap();
    let request = format!("GET /{path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    response
}
