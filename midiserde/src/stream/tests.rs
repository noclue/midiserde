//! Poll `JsonBody::detached` and its producer on one thread, so Miri can run
//! these without a runtime.
//!
//! `cargo +nightly miri test -p midiserde --features stream --lib stream::`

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
    let (mut body, mut producer) = JsonBody::detached(value.clone(), 2, buffer_size, None);
    let permits = body.permits();
    let got = drive(&mut body, &mut producer, buffer_size).unwrap();
    assert_eq!(got, expected.as_bytes());
    assert_eq!(super::serialized_len(&value), expected.len() as u64);
    drop(body);
    drop(producer);
    assert_eq!(permits.available_permits(), 2);

    let len = super::serialized_len(&value);
    let (mut sized, mut sized_producer) = JsonBody::detached(value, 2, buffer_size, Some(len));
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
    let inner: &Vec<u8> = &shared;
    assert_eq!(inner, &[1, 2, 3]);
    assert_json(shared, 3);
}

#[test]
fn drop_body_before_bytes_and_poll_after_end() {
    let (mut body, mut producer) = JsonBody::detached("ok".to_owned(), 1, 1, None);
    let permits = body.permits();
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
    assert_eq!(permits.available_permits(), 1);

    let (mut done, mut done_producer) = JsonBody::detached(0u64, 1, 1, None);
    assert!(matches!(poll_body(&mut done), Poll::Pending));
    let _ = poll_producer(&mut done_producer);
    let frame = match poll_body(&mut done) {
        Poll::Ready(Some(Ok(bytes))) => bytes,
        other => panic!("expected the only frame, got {other:?}"),
    };
    assert!(done.is_end_stream());
    assert_eq!(&frame[..], b"0");
    assert!(matches!(poll_body(&mut done), Poll::Ready(None)));
    drop(frame);
}

fn consume_body(body: JsonBody) {
    drop(body);
}

#[test]
fn drop_body_by_value_after_one_poll() {
    let (mut body, mut producer) = JsonBody::detached("ok".to_owned(), 1, 1, None);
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

    let (mut body, mut producer) = JsonBody::detached(Boom, 1, 64, None);
    let permits = body.permits();
    assert!(matches!(poll_body(&mut body), Poll::Pending));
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
    drop(body);
    assert_eq!(permits.available_permits(), 1);

    let (mut next, mut next_producer) = JsonBody::detached(7u64, 1, 64, None);
    let got = drive(&mut next, &mut next_producer, 64).unwrap();
    assert_eq!(got, b"7");
}

#[test]
fn held_frames_block_the_next_acquire() {
    for count in [1usize, 2, 4] {
        let payload = "x".repeat((count + 1) * 8);
        let expected = miniserde::json::to_string(&payload);
        let (mut body, mut producer) = JsonBody::detached(payload, count, 8, None);
        let mut held = Vec::new();
        for _ in 0..count {
            assert!(matches!(poll_body(&mut body), Poll::Pending));
            let _ = poll_producer(&mut producer);
            match poll_body(&mut body) {
                Poll::Ready(Some(Ok(bytes))) => held.push(bytes),
                other => panic!("expected a frame, got {other:?}"),
            }
        }
        assert!(matches!(poll_body(&mut body), Poll::Pending));
        assert!(matches!(poll_producer(&mut producer), Poll::Pending));
        assert!(matches!(poll_body(&mut body), Poll::Pending));
        let mut copied = Vec::new();
        for frame in &held {
            copied.extend_from_slice(frame);
        }
        drop(held.pop());
        copied.extend(drive(&mut body, &mut producer, 8).unwrap());
        assert_eq!(copied, expected.as_bytes(), "count {count}");
    }
}

#[test]
fn producer_dropped_early_stops_and_returns_the_buffer() {
    let (mut body, producer) = JsonBody::detached("hi".to_owned(), 1, 8, None);
    let permits = body.permits();
    assert!(matches!(poll_body(&mut body), Poll::Pending));
    drop(producer);
    match poll_body(&mut body) {
        Poll::Ready(Some(Err(StreamError::SerializerStopped))) => {}
        other => panic!("expected SerializerStopped, got {other:?}"),
    }
    assert!(matches!(poll_body(&mut body), Poll::Ready(None)));
    drop(body);
    assert_eq!(permits.available_permits(), 1);
}

#[test]
fn waiting_body_dropped_with_frames_held() {
    struct W(AtomicBool);

    impl std::task::Wake for W {
        fn wake(self: Arc<Self>) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    let (mut body, mut producer) = JsonBody::detached("x".repeat(32), 1, 8, None);
    assert!(matches!(poll_body(&mut body), Poll::Pending));
    let _ = poll_producer(&mut producer);
    let frame = match poll_body(&mut body) {
        Poll::Ready(Some(Ok(bytes))) => bytes,
        other => panic!("expected a frame, got {other:?}"),
    };
    let w = Arc::new(W(AtomicBool::new(false)));
    let waker = Waker::from(Arc::clone(&w));
    let mut cx = Context::from_waker(&waker);
    assert!(Pin::new(&mut body).poll_frame(&mut cx).is_pending());
    let permits = body.permits();
    drop(waker);
    drop(body);
    drop(producer);
    drop(frame);
    assert_eq!(permits.available_permits(), 1);
    assert_eq!(Arc::strong_count(&w), 1);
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
    let (body, producer) = JsonBody::detached(value, 1, buffer_size, Some(expected));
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
fn length_mismatch_releases_the_value() {
    struct Tracked {
        inner: Flip,
        _alive: Arc<()>,
    }
    impl Serialize for Tracked {
        fn begin(&self) -> Fragment<'_> {
            self.inner.begin()
        }
    }
    // The length pass sees `"ab"` (4 bytes), the second pass writes `"hello"`.
    // Its first 4-byte chunk reaches `expected` without finishing, so the body
    // fails on that chunk while the producer, mid-value, still holds it.
    let alive = Arc::new(());
    let value = Tracked {
        inner: Flip {
            long: AtomicBool::new(false),
        },
        _alive: Arc::clone(&alive),
    };
    let expected = super::serialized_len(&value);
    assert_eq!(expected, 4);
    let (mut body, mut producer) = JsonBody::detached(value, 2, 4, Some(expected));
    let err = drive(&mut body, &mut producer, 4).unwrap_err();
    assert!(matches!(
        err,
        StreamError::LengthMismatch {
            expected: 4,
            actual: 4
        }
    ));
    assert_eq!(
        Arc::strong_count(&alive),
        2,
        "producer still holds the value"
    );
    // The body is kept around; its job sender is already gone, so the producer exits.
    assert!(poll_producer(&mut producer).is_ready());
    assert_eq!(Arc::strong_count(&alive), 1);
    drop(body);
}

#[test]
#[should_panic(expected = "buffer_size must be at most isize::MAX")]
fn build_rejects_oversized_buffer() {
    let _ = super::BodySerializer::builder()
        .buffer_size(usize::MAX)
        .worker_count(1)
        .build();
}
