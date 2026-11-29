//! Poll `JsonBody::detached` and its producer on one thread, so Miri can run
//! these without a runtime.
//!
//! `cargo +nightly miri test -p midiserde --features reqwest --lib reqwest::`

use std::borrow::Cow;
use std::future::Future;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll, Waker};

use bytes::Bytes;
use http_body::Body as _;
use miniserde::ser::{Fragment, Seq, Serialize};

use super::pool::BufferPool;
use super::{JsonBody, StreamError};
use crate::Shared;

fn poll_body(body: &mut JsonBody) -> Poll<Option<Result<Bytes, StreamError>>> {
    let waker = Waker::noop();
    let mut cx = Context::from_waker(waker);
    match Pin::new(&mut *body).poll_frame(&mut cx) {
        Poll::Pending => Poll::Pending,
        Poll::Ready(None) => Poll::Ready(None),
        Poll::Ready(Some(Ok(frame))) => {
            Poll::Ready(Some(Ok(frame.into_data().expect("data frame"))))
        }
        Poll::Ready(Some(Err(err))) => Poll::Ready(Some(Err(err))),
    }
}

fn poll_producer(producer: &mut Pin<Box<dyn Future<Output = ()>>>) -> Poll<()> {
    let waker = Waker::noop();
    let mut cx = Context::from_waker(waker);
    producer.as_mut().poll(&mut cx)
}

/// Poll the body, then the producer, then the body. A no-op waker is never
/// woken, so this order is what makes a chunk show up.
fn drive(
    body: &mut JsonBody,
    producer: &mut Pin<Box<dyn Future<Output = ()>>>,
    buffer_size: usize,
) -> Result<Vec<u8>, StreamError> {
    let mut out = Vec::new();
    loop {
        if body.is_end_stream() {
            assert!(matches!(poll_body(body), Poll::Ready(None)));
            return Ok(out);
        }
        match poll_body(body) {
            Poll::Ready(Some(Err(err))) => return Err(err),
            Poll::Ready(None) => return Ok(out),
            Poll::Ready(Some(Ok(_))) => panic!("a reply was waiting before the producer ran"),
            Poll::Pending => {}
        }
        let _ = poll_producer(producer);
        match poll_body(body) {
            Poll::Ready(None) => return Ok(out),
            Poll::Ready(Some(Err(err))) => return Err(err),
            Poll::Pending => panic!("still pending after the producer ran"),
            Poll::Ready(Some(Ok(bytes))) => {
                assert!(!bytes.is_empty());
                let finished = body.is_end_stream();
                if !finished {
                    assert_eq!(bytes.len(), buffer_size);
                }
                out.extend_from_slice(&bytes);
                if finished {
                    assert!(matches!(poll_body(body), Poll::Ready(None)));
                    return Ok(out);
                }
            }
        }
    }
}

fn assert_json<T>(value: T, buffer_size: usize)
where
    T: Serialize + Clone + 'static,
{
    let expected = miniserde::json::to_string(&value);
    let pool = BufferPool::lazy(2, buffer_size);
    let (mut body, mut producer) = JsonBody::detached(value.clone(), Arc::clone(&pool), None);
    let got = drive(&mut body, &mut producer, buffer_size).unwrap();
    assert_eq!(got, expected.as_bytes());
    assert_eq!(super::serialized_len(&value), expected.len() as u64);

    let len = super::serialized_len(&value);
    let (mut sized, mut sized_producer) = JsonBody::detached(value, pool, Some(len));
    assert_eq!(
        http_body::Body::size_hint(&sized).exact(),
        Some(expected.len() as u64)
    );
    let got = drive(&mut sized, &mut sized_producer, buffer_size).unwrap();
    assert_eq!(got, expected.as_bytes());
    assert_eq!(http_body::Body::size_hint(&sized).exact(), Some(0));
}

#[test]
fn auto_traits() {
    fn send<T: Send>() {}
    fn sync<T: Sync>() {}
    fn unpin<T: Unpin>() {}
    send::<JsonBody>();
    sync::<JsonBody>();
    unpin::<JsonBody>();
}

#[test]
fn one_byte_frames_match_miniserde() {
    assert_json(0u64, 1);
    assert_json((), 1);
    assert_json(true, 1);
    assert_json("hi".to_owned(), 1);
    assert_json(vec![1u64, 2, 3], 1);
}

#[test]
fn shared_arc() {
    let shared = Shared(Arc::new(vec![1u8, 2, 3]));
    assert_json(shared, 3);
}

#[test]
fn drop_body_before_bytes_and_poll_after_end() {
    let pool = BufferPool::lazy(1, 1);
    let (mut body, mut producer) = JsonBody::detached("ok".to_owned(), Arc::clone(&pool), None);
    assert!(matches!(poll_body(&mut body), Poll::Pending));
    let _ = poll_producer(&mut producer);
    let held = match poll_body(&mut body) {
        Poll::Ready(Some(Ok(bytes))) => bytes,
        other => panic!("expected a frame, got {other:?}"),
    };
    assert!(!body.is_end_stream());
    drop(body);
    drop(producer);
    drop(held);

    let (mut done, mut done_producer) = JsonBody::detached(0u64, pool, None);
    assert!(matches!(poll_body(&mut done), Poll::Pending));
    let _ = poll_producer(&mut done_producer);
    let frame = match poll_body(&mut done) {
        Poll::Ready(Some(Ok(bytes))) => bytes,
        other => panic!("expected the only frame, got {other:?}"),
    };
    assert!(done.is_end_stream());
    assert_eq!(&frame[..], b"0");
    // The only pool buffer is still inside `frame`.
    assert!(matches!(poll_body(&mut done), Poll::Ready(None)));
    drop(frame);
}

fn consume_body(body: JsonBody) {
    drop(body);
}

#[test]
fn drop_body_by_value_after_one_poll() {
    let pool = BufferPool::lazy(1, 1);
    let (mut body, mut producer) = JsonBody::detached("ok".to_owned(), pool, None);
    assert!(matches!(poll_body(&mut body), Poll::Pending));
    let _ = poll_producer(&mut producer);
    let held = match poll_body(&mut body) {
        Poll::Ready(Some(Ok(bytes))) => bytes,
        other => panic!("expected a frame, got {other:?}"),
    };
    consume_body(body);
    assert_eq!(&held[..], b"\"");
    drop(held);
}

#[test]
fn woken_waiter_dropped_without_repoll() {
    let pool = BufferPool::lazy(1, 64);
    let (mut a, mut a_producer) = JsonBody::detached("alpha".to_owned(), Arc::clone(&pool), None);
    let (mut b, b_producer) = JsonBody::detached("beta".to_owned(), Arc::clone(&pool), None);
    let (mut c, mut c_producer) = JsonBody::detached("gamma".to_owned(), Arc::clone(&pool), None);

    assert!(matches!(poll_body(&mut a), Poll::Pending));
    let _ = poll_producer(&mut a_producer);
    let held = match poll_body(&mut a) {
        Poll::Ready(Some(Ok(bytes))) => bytes,
        other => panic!("A should take the only buffer, got {other:?}"),
    };
    assert!(matches!(poll_body(&mut b), Poll::Pending));
    assert!(matches!(poll_body(&mut c), Poll::Pending));
    assert!(pool.pending_count() >= 2);

    drop(held);
    drop(b);
    drop(b_producer);
    assert!(matches!(poll_body(&mut c), Poll::Pending));
    let _ = poll_producer(&mut c_producer);
    match poll_body(&mut c) {
        Poll::Ready(Some(Ok(bytes))) => assert_eq!(&bytes[..], b"\"gamma\""),
        other => panic!("C should acquire the buffer after B is dropped, got {other:?}"),
    }
}

#[test]
fn panic_returns_buffer_to_pool() {
    struct Boom;
    impl Serialize for Boom {
        fn begin(&self) -> Fragment<'_> {
            struct Iter {
                n: u8,
                val: u64,
            }
            impl Seq for Iter {
                fn next(&mut self) -> Option<&dyn Serialize> {
                    if self.n == 1 {
                        panic!("boom");
                    }
                    self.n += 1;
                    Some(&self.val)
                }
            }
            Fragment::Seq(Box::new(Iter { n: 0, val: 1 }))
        }
    }

    let pool = BufferPool::lazy(1, 64);
    let (mut body, mut producer) = JsonBody::detached(Boom, Arc::clone(&pool), None);
    assert!(matches!(poll_body(&mut body), Poll::Pending));
    // The first poll acquired, and so allocated, the buffer.
    let allocs = pool.alloc_count();
    assert_eq!(allocs, 1);
    let panicked = catch_unwind(AssertUnwindSafe(|| {
        let _ = poll_producer(&mut producer);
    }));
    assert!(panicked.is_err());
    drop(producer);
    match poll_body(&mut body) {
        Poll::Ready(Some(Err(StreamError::SerializerStopped))) => {}
        other => panic!("expected SerializerStopped, got {other:?}"),
    }
    assert!(body.is_end_stream());
    assert!(matches!(poll_body(&mut body), Poll::Ready(None)));

    let (mut next, mut next_producer) = JsonBody::detached(7u64, Arc::clone(&pool), None);
    let got = drive(&mut next, &mut next_producer, 64).unwrap();
    assert_eq!(got, b"7");
    assert_eq!(pool.alloc_count(), allocs);
}

#[test]
fn producer_dropped_early_stops_and_returns_the_buffer() {
    let pool = BufferPool::lazy(1, 8);
    let (mut body, producer) = JsonBody::detached("hi".to_owned(), Arc::clone(&pool), None);
    assert!(matches!(poll_body(&mut body), Poll::Pending));
    drop(producer);
    match poll_body(&mut body) {
        Poll::Ready(Some(Err(StreamError::SerializerStopped))) => {}
        other => panic!("expected SerializerStopped, got {other:?}"),
    }
    assert!(matches!(poll_body(&mut body), Poll::Ready(None)));
    assert!(pool.acquire(pool.alloc_body_id(), Waker::noop()).is_some());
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

fn mismatch(buffer_size: usize, long: bool) -> (JsonBody, Pin<Box<dyn Future<Output = ()>>>, u64) {
    let value = Flip {
        long: AtomicBool::new(long),
    };
    let expected = super::serialized_len(&value);
    let pool = BufferPool::lazy(1, buffer_size);
    let (body, producer) = JsonBody::detached(value, pool, Some(expected));
    (body, producer, expected)
}

#[test]
fn sized_length_mismatch_modes() {
    let (mut body, mut producer, expected) = mismatch(32, true);
    let err = drive(&mut body, &mut producer, 32).unwrap_err();
    assert!(body.is_end_stream());
    match err {
        StreamError::LengthMismatch {
            expected: got_expected,
            actual,
        } => {
            assert!(actual < got_expected);
            assert_eq!(got_expected, expected);
            assert_eq!(expected, 7);
            assert_eq!(actual, 4);
        }
        other => panic!("{other:?}"),
    }

    let (mut body, mut producer, expected) = mismatch(32, false);
    let err = drive(&mut body, &mut producer, 32).unwrap_err();
    match err {
        StreamError::LengthMismatch {
            expected: got_expected,
            actual,
        } => {
            assert!(actual > got_expected);
            assert_eq!(got_expected, expected);
            assert_eq!(expected, 4);
            assert_eq!(actual, 7);
        }
        other => panic!("{other:?}"),
    }

    let (mut body, mut producer, _) = mismatch(4, false);
    let err = drive(&mut body, &mut producer, 4).unwrap_err();
    match err {
        StreamError::LengthMismatch { expected, actual } => {
            assert_eq!(expected, 4);
            assert_eq!(actual, 4);
            assert!(body.is_end_stream());
        }
        other => panic!("exact-boundary mismatch should fail on the first chunk, got {other:?}"),
    }
    assert!(matches!(poll_body(&mut body), Poll::Ready(None)));
}

#[test]
fn content_type_keeps_json_types_only() {
    use reqwest::header::{HeaderMap, HeaderValue, CONTENT_TYPE};

    fn apply(value: Option<&str>) -> HeaderValue {
        let mut headers = HeaderMap::new();
        if let Some(value) = value {
            headers.insert(CONTENT_TYPE, HeaderValue::try_from(value).unwrap());
        }
        super::set_json_content_type(&mut headers);
        headers.get(CONTENT_TYPE).unwrap().clone()
    }

    assert_eq!(apply(None), "application/json");
    assert_eq!(apply(Some("application/json")), "application/json");
    assert_eq!(apply(Some("Application/JSON")), "Application/JSON");
    assert_eq!(
        apply(Some("application/json; charset=utf-8")),
        "application/json; charset=utf-8"
    );
    assert_eq!(
        apply(Some("application/vnd.custom+json")),
        "application/vnd.custom+json"
    );
    assert_eq!(
        apply(Some("application/vnd.api+json; charset=utf-8")),
        "application/vnd.api+json; charset=utf-8"
    );
    assert_eq!(
        apply(Some("multipart/form-data; boundary=abc")),
        "application/json"
    );
    assert_eq!(
        apply(Some("application/x-www-form-urlencoded")),
        "application/json"
    );
    assert_eq!(apply(Some("text/plain")), "application/json");
    assert_eq!(apply(Some("+json")), "application/json");
    assert_eq!(apply(Some("application/+json")), "application/json");
    assert_eq!(
        apply(Some("text/plain, application/x+json")),
        "application/json"
    );
    assert_eq!(apply(Some("application/x+json")), "application/x+json");

    let mut headers = HeaderMap::new();
    headers.append(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers.append(
        CONTENT_TYPE,
        HeaderValue::from_static("application/vnd.custom+json"),
    );
    super::set_json_content_type(&mut headers);
    let kept: Vec<_> = headers.get_all(CONTENT_TYPE).iter().collect();
    assert_eq!(
        kept,
        [
            &HeaderValue::from_static("application/json"),
            &HeaderValue::from_static("application/vnd.custom+json"),
        ]
    );

    let mut mixed = HeaderMap::new();
    mixed.append(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    mixed.append(CONTENT_TYPE, HeaderValue::from_static("text/plain"));
    super::set_json_content_type(&mut mixed);
    assert_eq!(mixed.get(CONTENT_TYPE).unwrap(), "application/json");
    assert_eq!(mixed.get_all(CONTENT_TYPE).iter().count(), 1);

    let mut opaque = HeaderMap::new();
    opaque.insert(CONTENT_TYPE, HeaderValue::from_bytes(&[0xff]).unwrap());
    super::set_json_content_type(&mut opaque);
    assert_eq!(opaque.get(CONTENT_TYPE).unwrap(), "application/json");
}
