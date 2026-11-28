//! Poll `JsonBody` directly so Miri can run these without tokio or sockets.
//!
//! `cargo +nightly miri test -p midiserde --features reqwest --lib reqwest::`

use std::borrow::Cow;
use std::cell::Cell;
use std::marker::PhantomPinned;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll, Waker};

use bytes::Bytes;
use http_body::Body as _;
use miniserde::ser::{Fragment, Seq, Serialize};

use super::{BodySerializer, JsonBody, StreamError};
use crate::{AssertSend, SendSerialize, Shared};

// `Waker::noop` is 1.85. This module is only built with the `reqwest` feature,
// and reqwest 0.13 already requires that toolchain. The crate MSRV stays 1.78.
#[allow(clippy::incompatible_msrv)]
fn poll_frame<T>(body: &mut JsonBody<T>) -> Poll<Option<Result<Bytes, StreamError>>>
where
    T: SendSerialize + Send + Sync,
{
    let waker = Waker::noop();
    let mut cx = Context::from_waker(waker);
    match Pin::new(body).poll_frame(&mut cx) {
        Poll::Pending => Poll::Pending,
        Poll::Ready(None) => Poll::Ready(None),
        Poll::Ready(Some(Ok(frame))) => Poll::Ready(Some(Ok(frame.into_data().expect("data frame")))),
        Poll::Ready(Some(Err(err))) => Poll::Ready(Some(Err(err))),
    }
}

fn drive<T>(body: &mut JsonBody<T>, buffer_size: usize) -> Result<Vec<u8>, StreamError>
where
    T: SendSerialize + Send + Sync,
{
    let mut out = Vec::new();
    loop {
        match poll_frame(body) {
            Poll::Pending => panic!("buffer leaked: poll returned Pending with no frames held"),
            Poll::Ready(None) => return Ok(out),
            Poll::Ready(Some(Err(err))) => return Err(err),
            Poll::Ready(Some(Ok(bytes))) => {
                assert!(!bytes.is_empty());
                let finished = body.is_end_stream();
                if !finished {
                    assert_eq!(bytes.len(), buffer_size);
                }
                out.extend_from_slice(&bytes);
                if finished {
                    assert!(matches!(poll_frame(body), Poll::Ready(None)));
                    return Ok(out);
                }
            }
        }
    }
}

fn assert_json<T>(value: T, buffer_size: usize)
where
    T: Serialize + SendSerialize + Send + Sync + Clone + 'static,
{
    let expected = miniserde::json::to_string(&value);
    let ser = BodySerializer::builder()
        .buffer_count(2)
        .buffer_size(buffer_size)
        .build();
    let mut body = ser.to_http_body(value.clone());
    let got = drive(&mut body, buffer_size).unwrap();
    assert_eq!(got, expected.as_bytes());
    assert_eq!(super::serialized_len(&value), expected.len() as u64);

    let mut sized = ser.to_sized_http_body(value);
    assert_eq!(
        http_body::Body::size_hint(&sized).exact(),
        Some(expected.len() as u64)
    );
    let got = drive(&mut sized, buffer_size).unwrap();
    assert_eq!(got, expected.as_bytes());
    assert_eq!(http_body::Body::size_hint(&sized).exact(), Some(0));
}

#[test]
fn auto_traits() {
    fn send<T: Send>() {}
    fn sync<T: Sync>() {}
    fn unpin<T: Unpin>() {}
    send::<JsonBody<u32>>();
    sync::<JsonBody<u32>>();
    sync::<JsonBody<Cell<u32>>>();
    unpin::<JsonBody<PhantomPinned>>();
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
fn shared_arc_and_assert_send() {
    let shared = Shared(Arc::new(vec![1u8, 2, 3]));
    assert_json(shared, 3);

    struct Foreign(u32);
    impl Serialize for Foreign {
        fn begin(&self) -> Fragment<'_> {
            Fragment::U64(u64::from(self.0))
        }
    }
    let wrapped = unsafe { AssertSend::new(Foreign(9)) };
    let expected = miniserde::json::to_string(&wrapped);
    let ser = BodySerializer::new();
    let mut body = ser.to_http_body(wrapped);
    let got = drive(&mut body, 8).unwrap();
    assert_eq!(got, expected.as_bytes());
}

#[test]
fn drop_body_before_bytes_and_poll_after_end() {
    let ser = BodySerializer::builder()
        .buffer_count(1)
        .buffer_size(1)
        .build();
    let mut body = ser.to_http_body("ok".to_owned());
    let held = match poll_frame(&mut body) {
        Poll::Ready(Some(Ok(bytes))) => bytes,
        other => panic!("expected a frame, got {other:?}"),
    };
    assert!(!body.is_end_stream());
    drop(body);
    drop(held);

    let mut done = ser.to_http_body(0u64);
    let frame = match poll_frame(&mut done) {
        Poll::Ready(Some(Ok(bytes))) => bytes,
        other => panic!("expected the only frame, got {other:?}"),
    };
    assert!(done.is_end_stream());
    assert_eq!(&frame[..], b"0");
    // The only pool buffer is still inside `frame`.
    assert!(matches!(poll_frame(&mut done), Poll::Ready(None)));
    drop(frame);
}

fn consume_body<T>(body: JsonBody<T>)
where
    T: SendSerialize + Send + Sync,
{
    drop(body);
}

#[test]
fn drop_body_by_value_after_one_poll() {
    let ser = BodySerializer::builder()
        .buffer_count(1)
        .buffer_size(1)
        .build();
    let mut body = ser.to_http_body("ok".to_owned());
    let held = match poll_frame(&mut body) {
        Poll::Ready(Some(Ok(bytes))) => bytes,
        other => panic!("expected a frame, got {other:?}"),
    };
    consume_body(body);
    assert_eq!(&held[..], b"\"");
    drop(held);
}

#[test]
fn woken_waiter_dropped_without_repoll() {
    let ser = BodySerializer::builder()
        .buffer_count(1)
        .buffer_size(64)
        .build();
    let mut a = ser.to_http_body("alpha".to_owned());
    let mut b = ser.to_http_body("beta".to_owned());
    let mut c = ser.to_http_body("gamma".to_owned());

    let held = match poll_frame(&mut a) {
        Poll::Ready(Some(Ok(bytes))) => bytes,
        other => panic!("A should take the only buffer, got {other:?}"),
    };
    assert!(matches!(poll_frame(&mut b), Poll::Pending));
    assert!(matches!(poll_frame(&mut c), Poll::Pending));
    assert!(ser.__pending_count() >= 2);

    drop(held);
    drop(b);
    match poll_frame(&mut c) {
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
    unsafe impl SendSerialize for Boom {}

    let ser = BodySerializer::builder()
        .buffer_count(1)
        .buffer_size(64)
        .build();
    let allocs = ser.__alloc_count();
    let mut body = ser.to_http_body(Boom);
    let panicked = catch_unwind(AssertUnwindSafe(|| {
        let _ = poll_frame(&mut body);
    }));
    assert!(panicked.is_err());
    assert!(body.is_end_stream());
    assert!(matches!(poll_frame(&mut body), Poll::Ready(None)));

    let mut next = ser.to_http_body(7u64);
    let got = drive(&mut next, 64).unwrap();
    assert_eq!(got, b"7");
    assert_eq!(ser.__alloc_count(), allocs);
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

unsafe impl SendSerialize for Flip {}

#[test]
fn sized_length_mismatch_modes() {
    let underflow = BodySerializer::builder()
        .buffer_count(1)
        .buffer_size(32)
        .build();
    let mut body = underflow.to_sized_http_body(Flip {
        long: AtomicBool::new(true),
    });
    let err = drive(&mut body, 32).unwrap_err();
    assert!(body.is_end_stream());
    assert!(err.actual() < err.expected());
    assert_eq!(err.expected(), 7);
    assert_eq!(err.actual(), 4);

    let overflow = BodySerializer::builder()
        .buffer_count(1)
        .buffer_size(32)
        .build();
    let mut body = overflow.to_sized_http_body(Flip {
        long: AtomicBool::new(false),
    });
    let err = drive(&mut body, 32).unwrap_err();
    assert!(err.actual() > err.expected());
    assert_eq!(err.expected(), 4);
    assert_eq!(err.actual(), 7);

    let boundary = BodySerializer::builder()
        .buffer_count(1)
        .buffer_size(4)
        .build();
    let mut body = boundary.to_sized_http_body(Flip {
        long: AtomicBool::new(false),
    });
    match poll_frame(&mut body) {
        Poll::Ready(Some(Err(err))) => {
            assert_eq!(err.expected(), 4);
            assert_eq!(err.actual(), 4);
            assert!(body.is_end_stream());
        }
        other => panic!("exact-boundary mismatch should fail on the first chunk, got {other:?}"),
    }
    assert!(matches!(poll_frame(&mut body), Poll::Ready(None)));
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
