//! ureq helpers: framing, redirects, length changes, and the send-loop questions
//! in the blocking-streaming design.
#![cfg(feature = "ureq")]

use std::io::{self, ErrorKind, Read};
use std::net::TcpListener;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use midiserde::blocking::ureq::RequestBuilderExt;
use midiserde::blocking::LengthMismatch;
use miniserde::ser::{Fragment, Serialize};
use std::borrow::Cow;

#[path = "support/http1.rs"]
mod http1;

use http1::{serve_once, url_for, write_response, HttpMessage};

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder().build().into()
}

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

fn hits() -> (Counted, Arc<AtomicUsize>) {
    let hits = Arc::new(AtomicUsize::new(0));
    (
        Counted {
            hits: Arc::clone(&hits),
        },
        hits,
    )
}

fn io_error(err: &ureq::Error) -> &io::Error {
    match err {
        ureq::Error::Io(err) => err,
        other => panic!("expected ureq::Error::Io, got {other:?}"),
    }
}

#[test]
fn helpers_reject_framing_headers_before_walking_or_connecting() {
    for header in ["content-length", "transfer-encoding"] {
        for sized in [false, true] {
            let (value, walks) = hits();
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let url = url_for(listener.local_addr().unwrap());
            let err = if sized {
                agent()
                    .post(&url)
                    .header(header, "1")
                    .send_json_stream_sized(&value)
                    .unwrap_err()
            } else {
                agent()
                    .post(&url)
                    .header(header, "1")
                    .send_json_stream(&value)
                    .unwrap_err()
            };
            let io_err = io_error(&err);
            assert_eq!(io_err.kind(), ErrorKind::InvalidInput);
            assert!(
                io_err.to_string().contains(header),
                "error should name {header}: {io_err}"
            );
            assert_eq!(walks.load(Ordering::SeqCst), 0);
            let accepted = listener.accept();
            assert!(
                accepted.is_err(),
                "{header} sized={sized} connected despite the error"
            );
            assert_eq!(accepted.unwrap_err().kind(), ErrorKind::WouldBlock);
        }
    }
}

#[test]
fn helpers_set_or_keep_content_type_and_walk_once_per_pass() {
    let (tx, rx) = mpsc::channel();
    let (addr, server) = serve_once(move |stream, request| {
        tx.send(request.clone()).unwrap();
        write_response(stream, 200, "OK", "", b"{}").unwrap();
    });
    let (value, walks) = hits();
    let response = agent()
        .post(url_for(addr))
        .send_json_stream(&value)
        .unwrap();
    assert_eq!(response.status(), 200);
    let request = rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(request.header("content-type"), Some("application/json"));
    assert!(request.header("content-length").is_none());
    assert_eq!(request.header("transfer-encoding"), Some("chunked"));
    assert_eq!(request.body, b"\"ok\"");
    assert_eq!(walks.load(Ordering::SeqCst), 1);
    server.join().unwrap();

    let (tx, rx) = mpsc::channel();
    let (addr, server) = serve_once(move |stream, request| {
        tx.send(request.clone()).unwrap();
        write_response(stream, 200, "OK", "", b"{}").unwrap();
    });
    let (value, walks) = hits();
    let response = agent()
        .post(url_for(addr))
        .header("content-type", "application/vnd.example+json")
        .send_json_stream_sized(&value)
        .unwrap();
    assert_eq!(response.status(), 200);
    let request = rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(
        request.header("content-type"),
        Some("application/vnd.example+json")
    );
    assert_eq!(request.header("content-length"), Some("4"));
    assert!(request.header("transfer-encoding").is_none());
    assert_eq!(request.body, b"\"ok\"");
    assert_eq!(walks.load(Ordering::SeqCst), 2, "length pass plus stream");
    server.join().unwrap();
}

#[test]
fn redirect_307_is_not_followed_and_the_body_is_not_reread() {
    let (value, walks) = hits();
    let (addr, server) = serve_once(|stream, request| {
        assert_eq!(request.body, b"\"ok\"");
        write_response(
            stream,
            307,
            "Temporary Redirect",
            "Location: http://127.0.0.1/elsewhere\r\n",
            b"",
        )
        .unwrap();
    });
    let err = agent()
        .post(url_for(addr))
        .send_json_stream(&value)
        .unwrap_err();
    assert!(
        matches!(err, ureq::Error::RedirectFailed),
        "expected RedirectFailed, got {err:?}"
    );
    assert_eq!(walks.load(Ordering::SeqCst), 1);
    server.join().unwrap();
}

#[test]
fn sized_length_change_is_invalid_data_and_a_short_body() {
    let (tx, rx) = mpsc::channel::<HttpMessage>();
    let (addr, server) = serve_once(move |stream, request| {
        let _ = write_response(stream, 200, "OK", "", b"");
        tx.send(request.clone()).ok();
    });
    let err = agent()
        .post(url_for(addr))
        .send_json_stream_sized(&Flip {
            long: AtomicBool::new(false),
        })
        .unwrap_err();
    let io_err = io_error(&err);
    assert_eq!(io_err.kind(), ErrorKind::InvalidData);
    let mismatch = io_err
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<LengthMismatch>())
        .expect("LengthMismatch");
    assert!(mismatch.is_too_long());
    assert_eq!(mismatch.expected, 4);
    let request = rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(request.header("content-length"), Some("4"));
    assert!(
        request.body.len() < 4,
        "peer saw a complete body: {request:?}"
    );
    server.join().unwrap();
}

/// A reader that yields one byte and then `Ok(0)` while `hold` is set.
///
/// ureq 3.6.0, sized mode: `send_body` keeps calling `read` until
/// `can_proceed()`, and `Ok(0)` does not make it proceed. The loop spins.
struct EarlyEof {
    calls: Arc<AtomicUsize>,
    hold: Arc<AtomicBool>,
}

impl Read for EarlyEof {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let call = self.calls.fetch_add(1, Ordering::SeqCst);
        if buf.is_empty() {
            return Ok(0);
        }
        if call == 0 {
            buf[0] = b'x';
            return Ok(1);
        }
        if self.hold.load(Ordering::SeqCst) {
            return Ok(0);
        }
        Err(io::Error::new(ErrorKind::BrokenPipe, "stop the probe"))
    }
}

#[test]
fn ureq_sized_send_spins_when_the_reader_ends_before_content_length() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let sink = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut buf = [0u8; 1024];
        let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
        loop {
            match stream.read(&mut buf) {
                Ok(0) => break,
                Ok(_) => {}
                Err(err)
                    if err.kind() == ErrorKind::TimedOut || err.kind() == ErrorKind::WouldBlock => {
                }
                Err(_) => break,
            }
        }
    });

    let calls = Arc::new(AtomicUsize::new(0));
    let hold = Arc::new(AtomicBool::new(true));
    let calls_probe = Arc::clone(&calls);
    let hold_probe = Arc::clone(&hold);
    let url = url_for(addr);
    let worker = thread::spawn(move || {
        let mut body = EarlyEof {
            calls: calls_probe,
            hold: hold_probe,
        };
        agent()
            .post(url)
            .header("content-type", "application/json")
            .header("content-length", "100")
            .send(ureq::SendBody::from_reader(&mut body))
            .map(|_| ())
            .map_err(|err| err.to_string())
    });

    let started = Instant::now();
    while started.elapsed() < Duration::from_millis(200) && calls.load(Ordering::SeqCst) < 1_000 {
        thread::sleep(Duration::from_millis(10));
    }
    let spun = calls.load(Ordering::SeqCst) >= 1_000;
    hold.store(false, Ordering::SeqCst);
    let result = worker.join().unwrap();
    sink.join().unwrap();
    assert!(
        spun,
        "ureq returned before spinning on early EOF ({calls:?} reads): {result:?}"
    );
    // The probe then returns an error so the thread can finish. ureq surfaces it.
    assert!(
        result.is_err(),
        "expected the probe's error, got {result:?}"
    );
}

#[test]
fn ureq_drops_a_connection_after_a_read_error_and_does_not_reuse_it() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let (mut first, _) = listener.accept().expect("first connection");
        first.set_read_timeout(Some(Duration::from_secs(2))).ok();
        let first_request = http1::read_http(&mut first);
        drop(first);
        listener.set_nonblocking(true).unwrap();
        let started = Instant::now();
        let second = loop {
            match listener.accept() {
                Ok(pair) => break Some(pair),
                Err(err) if err.kind() == ErrorKind::WouldBlock => {
                    if started.elapsed() > Duration::from_secs(2) {
                        break None;
                    }
                    thread::sleep(Duration::from_millis(10));
                }
                Err(err) => panic!("{err}"),
            }
        };
        let mut second_ok = false;
        if let Some((mut stream, _)) = second {
            let _ = write_response(&mut stream, 200, "OK", "", b"pong");
            second_ok = true;
        }
        (first_request.ok(), second_ok)
    });

    let http = agent();
    let err = http
        .post(url_for(addr))
        .send_json_stream_sized(&Flip {
            long: AtomicBool::new(false),
        })
        .unwrap_err();
    assert_eq!(io_error(&err).kind(), ErrorKind::InvalidData);
    let response = http.get(url_for(addr)).call().unwrap();
    assert_eq!(response.status(), 200);
    let (first, second_ok) = server.join().unwrap();
    let first = first.expect("first request headers");
    assert!(
        first.ended_early,
        "failed upload was not cut short: {first:?}"
    );
    assert!(
        second_ok,
        "the request after the error did not arrive on a new connection"
    );
}

#[test]
fn ureq_does_not_reuse_a_connection_after_a_panic_in_read() {
    struct Boom;
    impl Serialize for Boom {
        fn begin(&self) -> Fragment<'_> {
            panic!("boom in read");
        }
    }

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let (mut first, _) = listener.accept().expect("panicking upload");
        first.set_read_timeout(Some(Duration::from_secs(2))).ok();
        let _ = http1::read_http(&mut first);
        drop(first);
        listener.set_nonblocking(true).unwrap();
        let started = Instant::now();
        loop {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    write_response(&mut stream, 200, "OK", "", b"pong").unwrap();
                    return true;
                }
                Err(err) if err.kind() == ErrorKind::WouldBlock => {
                    if started.elapsed() > Duration::from_secs(2) {
                        return false;
                    }
                    thread::sleep(Duration::from_millis(10));
                }
                Err(err) => panic!("{err}"),
            }
        }
    });

    let http = agent();
    let url = url_for(addr);
    let panicked = catch_unwind(AssertUnwindSafe(|| {
        let _ = http.post(&url).send_json_stream(&Boom);
    }));
    assert!(panicked.is_err());
    let response = http.get(&url).call().unwrap();
    assert_eq!(response.status(), 200);
    assert!(
        server.join().unwrap(),
        "no fresh connection after the panic"
    );
}
