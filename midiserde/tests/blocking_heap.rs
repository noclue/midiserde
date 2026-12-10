//! Peak heap for the HTTP/1.0 path, where an unsized body would be buffered.
#![cfg(feature = "tiny_http")]

use std::io::Write;
use std::net::TcpStream;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use midiserde::blocking::tiny_http::{respond_json, Framing};
use miniserde::ser::{Fragment, Serialize};

#[path = "support/tracking_alloc.rs"]
mod tracking;

#[path = "support/http1.rs"]
mod http1;

use tracking::{live_bytes, peak_live_bytes, reset_peak_to_current, TrackingAllocator};

#[global_allocator]
static ALLOC: TrackingAllocator = TrackingAllocator;

const LIMIT: usize = 256 * 1024;

struct Counted {
    hits: Arc<AtomicUsize>,
    body: String,
}

impl Serialize for Counted {
    fn begin(&self) -> Fragment<'_> {
        self.hits.fetch_add(1, Ordering::SeqCst);
        Fragment::Str(std::borrow::Cow::Borrowed(&self.body))
    }
}

fn serve(value: Counted, framing: Framing) -> (std::net::SocketAddr, thread::JoinHandle<usize>) {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let addr = server.server_addr().to_ip().unwrap();
    let hits = Arc::clone(&value.hits);
    let thread = thread::spawn(move || {
        let request = server.recv().expect("request");
        respond_json(request, 200u16, &value, framing).unwrap();
        hits.load(Ordering::SeqCst)
    });
    (addr, thread)
}

fn megabyte() -> Counted {
    Counted {
        hits: Arc::new(AtomicUsize::new(0)),
        body: "a".repeat(1024 * 1024),
    }
}

#[test]
fn http10_chunked_framing_is_sent_sized_without_buffering_the_body() {
    let value = megabyte();
    let (addr, server) = serve(value, Framing::Chunked);
    thread::sleep(Duration::from_millis(50));
    reset_peak_to_current();
    let baseline = live_bytes();

    let mut stream = TcpStream::connect(addr).unwrap();
    stream
        .write_all(b"GET / HTTP/1.0\r\nHost: localhost\r\n\r\n")
        .unwrap();
    let (response, nbytes) = http1::read_response_discarding_body(&mut stream).unwrap();
    let walks = server.join().unwrap();

    assert!(
        response.header("transfer-encoding").is_none(),
        "{response:?}"
    );
    let length = response
        .header("content-length")
        .unwrap()
        .parse::<usize>()
        .unwrap();
    assert_eq!(nbytes, length);
    assert!(length > 1024 * 1024, "json length {length}");
    assert_eq!(walks, 2, "length pass and stream");
    let growth = peak_live_bytes().saturating_sub(baseline);
    assert!(
        growth < LIMIT,
        "HTTP/1.0 response grew the heap by {growth} bytes (limit {LIMIT})"
    );
}

#[test]
fn http10_head_chunked_framing_walks_once_and_does_not_buffer() {
    let value = megabyte();
    let (addr, server) = serve(value, Framing::Chunked);
    thread::sleep(Duration::from_millis(50));
    reset_peak_to_current();
    let baseline = live_bytes();

    let mut stream = TcpStream::connect(addr).unwrap();
    stream
        .write_all(b"HEAD / HTTP/1.0\r\nHost: localhost\r\n\r\n")
        .unwrap();
    let response = http1::read_headers(&mut stream).unwrap();
    let walks = server.join().unwrap();

    assert!(
        response.header("transfer-encoding").is_none(),
        "{response:?}"
    );
    assert!(response.header("content-length").is_some(), "{response:?}");
    assert_eq!(walks, 1, "length pass only");
    let growth = peak_live_bytes().saturating_sub(baseline);
    assert!(
        growth < LIMIT,
        "HTTP/1.0 HEAD grew the heap by {growth} bytes (limit {LIMIT})"
    );
}
