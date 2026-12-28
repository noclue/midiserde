//! tiny_http helpers: framing, empty statuses, `TE`, and length changes.
#![cfg(feature = "tiny_http")]

use std::borrow::Cow;
use std::io::{ErrorKind, Read, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;

use midiserde::blocking::tiny_http::{respond_json, Framing};
use midiserde::json;
use miniserde::ser::{Fragment, Serialize};

#[path = "support/http1.rs"]
mod http1;

use http1::{read_headers, read_http};

struct Counted {
    hits: Arc<AtomicUsize>,
}

impl Serialize for Counted {
    fn begin(&self) -> Fragment<'_> {
        self.hits.fetch_add(1, Ordering::SeqCst);
        Fragment::Str(Cow::Borrowed("ok"))
    }
}

struct Flip {
    long: AtomicBool,
}

impl Serialize for Flip {
    fn begin(&self) -> Fragment<'_> {
        if self.long.fetch_xor(true, Ordering::Relaxed) {
            Fragment::Str(Cow::Borrowed("hello"))
        } else {
            Fragment::Str(Cow::Borrowed("ab"))
        }
    }
}

fn counted() -> (Counted, Arc<AtomicUsize>) {
    let hits = Arc::new(AtomicUsize::new(0));
    (
        Counted {
            hits: Arc::clone(&hits),
        },
        hits,
    )
}

fn serve<T: Send + 'static>(
    handle: impl FnOnce(tiny_http::Request) -> T + Send + 'static,
) -> (std::net::SocketAddr, thread::JoinHandle<T>) {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let addr = server.server_addr().to_ip().unwrap();
    let thread = thread::spawn(move || {
        let request = server.recv().expect("request");
        handle(request)
    });
    (addr, thread)
}

fn exchange(addr: std::net::SocketAddr, request: &str) -> http1::HttpMessage {
    let mut stream = TcpStream::connect(addr).unwrap();
    stream.set_nodelay(true).ok();
    stream.write_all(request.as_bytes()).unwrap();
    read_http(&mut stream).unwrap()
}

#[test]
fn sized_response_over_the_default_threshold_keeps_content_length() {
    let value = "a".repeat(100_000);
    let expected = json::to_string(&value);
    let (addr, server) = serve(move |request| {
        respond_json(request, 200u16, &value, Framing::Sized).unwrap();
    });
    let response = exchange(
        addr,
        "GET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    );
    assert!(
        response.header("transfer-encoding").is_none(),
        "{response:?}"
    );
    assert_eq!(
        response.header("content-length"),
        Some(expected.len().to_string()).as_deref()
    );
    assert_eq!(response.header("content-type"), Some("application/json"));
    assert_eq!(response.body, expected.as_bytes());
    server.join().unwrap();
}

#[test]
fn head_http11_walks_zero_times_when_chunked_and_once_when_sized() {
    for (framing, walks_expected) in [(Framing::Chunked, 0), (Framing::Sized, 1)] {
        let (value, walks) = counted();
        let (addr, server) = serve(move |request| {
            respond_json(request, 200u16, &value, framing).unwrap();
            walks.load(Ordering::SeqCst)
        });
        let mut stream = TcpStream::connect(addr).unwrap();
        stream
            .write_all(b"HEAD / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
            .unwrap();
        let response = read_headers(&mut stream).unwrap();
        assert!(response.prelude.contains("200"), "{response:?}");
        if framing == Framing::Sized {
            assert_eq!(response.header("content-length"), Some("4"));
        }
        assert_eq!(server.join().unwrap(), walks_expected);
    }
}

#[test]
fn bodyless_statuses_do_not_walk_the_value() {
    for status in [204u16, 304] {
        for framing in [Framing::Chunked, Framing::Sized] {
            let (value, walks) = counted();
            let (addr, server) = serve(move |request| {
                respond_json(request, status, &value, framing).unwrap();
                walks.load(Ordering::SeqCst)
            });
            let response = exchange(
                addr,
                "GET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
            );
            assert!(
                response.prelude.contains(&status.to_string()),
                "{response:?}"
            );
            assert!(response.body.is_empty(), "{response:?}");
            assert_eq!(server.join().unwrap(), 0);
        }
    }
}

#[test]
fn te_chunked_forces_chunked_framing_and_a_length_change_still_fails() {
    let value = vec![1u32, 2, 3];
    let expected = json::to_string(&value);
    let (addr, server) = serve(move |request| {
        respond_json(request, 200u16, &value, Framing::Sized).unwrap();
    });
    let response = exchange(
        addr,
        "GET / HTTP/1.1\r\nHost: localhost\r\nTE: chunked\r\nConnection: close\r\n\r\n",
    );
    assert_eq!(response.header("transfer-encoding"), Some("chunked"));
    assert!(response.header("content-length").is_none(), "{response:?}");
    assert_eq!(response.body, expected.as_bytes());
    server.join().unwrap();

    let (addr, server) = serve(|request| {
        respond_json(
            request,
            200u16,
            &Flip {
                long: AtomicBool::new(false),
            },
            Framing::Sized,
        )
    });
    let _ = TcpStream::connect(addr).unwrap().write_all(
        b"GET / HTTP/1.1\r\nHost: localhost\r\nTE: chunked\r\nConnection: close\r\n\r\n",
    );
    let err = server.join().unwrap().unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidData);
}

/// `TE: identity` makes tiny_http buffer an unsized body. `Framing::Chunked`
/// switches to the sized path, which walks the value twice and sets a length.
#[test]
fn te_identity_makes_chunked_framing_sized() {
    for te in [
        "identity",
        "gzip, identity",
        "identity;q=0.5, chunked;q=0.1",
        "chunked, identity;q=inf",
        "chunked;q=2.0, identity;q=inf",
    ] {
        let (value, walks) = counted();
        let (addr, server) = serve(move |request| {
            respond_json(request, 200u16, &value, Framing::Chunked).unwrap();
            walks.load(Ordering::SeqCst)
        });
        let request =
            format!("GET / HTTP/1.1\r\nHost: localhost\r\nTE: {te}\r\nConnection: close\r\n\r\n");
        let response = exchange(addr, &request);
        assert_eq!(
            response.header("content-length"),
            Some("4"),
            "{te}: {response:?}"
        );
        assert!(
            response.header("transfer-encoding").is_none(),
            "{te}: {response:?}"
        );
        assert_eq!(response.body, b"\"ok\"");
        assert_eq!(server.join().unwrap(), 2, "{te}");
    }
}

/// `q=NaN` has no order, so the helper sends a sized body. The unit test in
/// `tiny_http.rs` covers a header long enough to panic `sort_by`: tiny_http 0.12
/// panics on that one itself.
#[test]
fn te_identity_with_nan_q_makes_chunked_framing_sized() {
    let (value, walks) = counted();
    let (addr, server) = serve(move |request| {
        respond_json(request, 200u16, &value, Framing::Chunked).unwrap();
        walks.load(Ordering::SeqCst)
    });
    let response = exchange(
        addr,
        "GET / HTTP/1.1\r\nHost: localhost\r\nTE: identity;q=NaN\r\nConnection: close\r\n\r\n",
    );
    assert_eq!(response.header("content-length"), Some("4"), "{response:?}");
    assert!(
        response.header("transfer-encoding").is_none(),
        "{response:?}"
    );
    assert_eq!(response.body, b"\"ok\"");
    assert_eq!(server.join().unwrap(), 2);
}

/// A `TE` that tiny_http would not resolve to identity stays chunked: one walk,
/// no `Content-Length`.
#[test]
fn te_that_does_not_resolve_to_identity_stays_chunked() {
    for te in ["identity;q=0", "chunked, identity", "gzip"] {
        let (value, walks) = counted();
        let (addr, server) = serve(move |request| {
            respond_json(request, 200u16, &value, Framing::Chunked).unwrap();
            walks.load(Ordering::SeqCst)
        });
        let request =
            format!("GET / HTTP/1.1\r\nHost: localhost\r\nTE: {te}\r\nConnection: close\r\n\r\n");
        let response = exchange(addr, &request);
        assert_eq!(
            response.header("transfer-encoding"),
            Some("chunked"),
            "{te}: {response:?}"
        );
        assert_eq!(response.body, b"\"ok\"");
        assert_eq!(server.join().unwrap(), 1, "{te}");
    }
}

#[test]
fn sized_length_change_fails_the_response_and_shortens_the_body() {
    let (addr, server) = serve(|request| {
        respond_json(
            request,
            200u16,
            &Flip {
                long: AtomicBool::new(false),
            },
            Framing::Sized,
        )
    });
    let mut stream = TcpStream::connect(addr).unwrap();
    stream
        .write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .unwrap();
    let response = read_http(&mut stream).unwrap();
    let err = server.join().unwrap().unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidData);
    assert_eq!(response.header("content-length"), Some("4"));
    assert!(
        response.ended_early || response.body.len() < 4,
        "client saw a full body: {response:?}"
    );
}

/// tiny_http 0.12 keeps the connection after `respond` returns `InvalidData`
/// and will parse another request on it. `respond` returns before flushing,
/// and the writer's `Drop` does not flush, so the failed response stays in
/// the 1 KiB buffer until a later flush or until the connection is dropped.
#[test]
fn failed_sized_response_keeps_the_connection_open() {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let addr = server.server_addr().to_ip().unwrap();
    let handle = thread::spawn(move || {
        let request = server.recv().expect("first request");
        let err = respond_json(
            request,
            200u16,
            &Flip {
                long: AtomicBool::new(false),
            },
            Framing::Sized,
        )
        .unwrap_err();
        let next = server
            .recv_timeout(std::time::Duration::from_millis(500))
            .ok()
            .flatten();
        let path = next.as_ref().map(|request| request.url().to_string());
        if let Some(request) = next {
            request.respond(tiny_http::Response::empty(200u16)).unwrap();
        }
        (err, path)
    });

    let mut stream = TcpStream::connect(addr).unwrap();
    stream.set_nodelay(true).ok();
    stream
        .set_read_timeout(Some(std::time::Duration::from_millis(100)))
        .unwrap();
    stream
        .write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\nConnection: keep-alive\r\n\r\n")
        .unwrap();
    let mut scratch = [0u8; 64];
    let stalled = stream.read(&mut scratch);
    assert!(
        matches!(
            stalled,
            Err(ref err)
                if err.kind() == ErrorKind::WouldBlock || err.kind() == ErrorKind::TimedOut
        ),
        "failed response was already flushed: {stalled:?} {scratch:?}"
    );
    stream
        .write_all(b"GET /next HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .unwrap();
    let (err, path) = handle.join().unwrap();
    assert_eq!(err.kind(), ErrorKind::InvalidData);
    assert_eq!(
        path.as_deref(),
        Some("/next"),
        "tiny_http did not read the next request on the failed connection"
    );
}

/// A pipelined second response is flushed in the same buffer as the short
/// body. A client that trusts `Content-Length` reads the next response as the
/// rest of the first body. tiny_http ignores a response `Connection` header,
/// so the helper cannot close the socket to prevent this.
#[test]
fn pipelined_response_is_written_into_the_short_body() {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let addr = server.server_addr().to_ip().unwrap();
    let handle = thread::spawn(move || {
        let request = server.recv().expect("first request");
        let err = respond_json(
            request,
            200u16,
            &Flip {
                long: AtomicBool::new(false),
            },
            Framing::Sized,
        )
        .unwrap_err();
        let next = server.recv().expect("pipelined request");
        next.respond(tiny_http::Response::from_string("NEXT"))
            .unwrap();
        err
    });

    let mut stream = TcpStream::connect(addr).unwrap();
    stream.set_nodelay(true).ok();
    stream
        .write_all(
            b"GET /a HTTP/1.1\r\nHost: localhost\r\nConnection: keep-alive\r\n\r\n\
              GET /b HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        )
        .unwrap();
    let err = handle.join().unwrap();
    assert_eq!(err.kind(), ErrorKind::InvalidData);

    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(2)))
        .unwrap();
    let mut buf = Vec::new();
    let mut tmp = [0u8; 1024];
    loop {
        match stream.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
            Err(err)
                if err.kind() == ErrorKind::WouldBlock || err.kind() == ErrorKind::TimedOut =>
            {
                break;
            }
            Err(err) => panic!("{err}"),
        }
    }
    let text = String::from_utf8_lossy(&buf);
    let header_end = text.find("\r\n\r\n").expect("first response headers") + 4;
    assert!(text[..header_end].contains("Content-Length: 4"), "{text}");
    assert!(
        text[header_end..].starts_with("HTTP/1.1"),
        "the bytes after the short body are not the next response: {text}"
    );
    assert!(text.contains("NEXT"), "{text}");
}

struct RecordingReader<R> {
    inner: R,
    sizes: Arc<std::sync::Mutex<Vec<usize>>>,
}

impl<R: Read> Read for RecordingReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.sizes.lock().unwrap().push(buf.len());
        self.inner.read(buf)
    }
}

#[test]
fn tiny_http_read_sizes_on_the_identity_and_chunked_paths() {
    // Identity and chunked both read through `std::io::copy`, which uses an
    // 8 KiB buffer. tiny_http's 1 KiB `BufWriter` does not shrink that.
    let value = "b".repeat(5_000);
    let sizes = Arc::new(std::sync::Mutex::new(Vec::new()));
    let recorded = Arc::clone(&sizes);
    let (addr, server) = serve(move |request| {
        let response =
            midiserde::blocking::tiny_http::json_response(&request, &value, Framing::Sized)
                .unwrap();
        let len = json::to_string(&value).len();
        let reader = RecordingReader {
            inner: response.into_reader(),
            sizes: recorded,
        };
        let response = tiny_http::Response::new(
            tiny_http::StatusCode(200),
            vec![
                tiny_http::Header::from_bytes(&b"Content-Type"[..], &b"application/json"[..])
                    .unwrap(),
            ],
            reader,
            Some(len),
            None,
        )
        .with_chunked_threshold(usize::MAX);
        request.respond(response).unwrap();
    });
    let response = exchange(
        addr,
        "GET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    );
    assert!(response.header("content-length").is_some());
    server.join().unwrap();
    let identity = sizes.lock().unwrap().clone();
    assert_eq!(
        identity,
        vec![8192, 8192],
        "identity reads use std::io::copy's 8 KiB buffer"
    );

    let sizes = Arc::new(std::sync::Mutex::new(Vec::new()));
    let recorded = Arc::clone(&sizes);
    let value = "b".repeat(5_000);
    let (addr, server) = serve(move |request| {
        let response =
            midiserde::blocking::tiny_http::json_response(&request, &value, Framing::Chunked)
                .unwrap();
        let reader = RecordingReader {
            inner: response.into_reader(),
            sizes: recorded,
        };
        let response = tiny_http::Response::new(
            tiny_http::StatusCode(200),
            vec![
                tiny_http::Header::from_bytes(&b"Content-Type"[..], &b"application/json"[..])
                    .unwrap(),
            ],
            reader,
            None,
            None,
        );
        request.respond(response).unwrap();
    });
    let _ = exchange(
        addr,
        "GET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    );
    server.join().unwrap();
    let chunked = sizes.lock().unwrap().clone();
    assert_eq!(
        chunked,
        vec![8192, 8192],
        "chunked reads also use an 8 KiB buffer"
    );
}
