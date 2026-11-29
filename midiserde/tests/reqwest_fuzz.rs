//! Long-buffer streaming fuzz against real worker threads.
#![cfg(all(feature = "reqwest", feature = "macros", feature = "base64"))]

use std::collections::VecDeque;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};
use std::time::{Duration, Instant};

use http_body::Body as _;
use midiserde::json;
use midiserde::reqwest::{serialized_len, BodySerializer, JsonBody, StreamError};
use miniserde::ser::Serialize;

#[path = "support/reqwest_fuzz_gen.rs"]
mod gen;

use gen::{FuzzValue, Sched, LONG_BUFFERS};

struct Park {
    thread: std::thread::Thread,
    woke: AtomicBool,
}

impl Wake for Park {
    fn wake(self: Arc<Self>) {
        self.woke.store(true, Ordering::SeqCst);
        self.thread.unpark();
    }
}

fn poll_body(
    body: &mut JsonBody,
    waker: &Waker,
) -> Poll<Option<Result<bytes::Bytes, StreamError>>> {
    let mut cx = Context::from_waker(waker);
    match Pin::new(&mut *body).poll_frame(&mut cx) {
        Poll::Pending => Poll::Pending,
        Poll::Ready(None) => Poll::Ready(None),
        Poll::Ready(Some(Err(err))) => Poll::Ready(Some(Err(err))),
        Poll::Ready(Some(Ok(frame))) => {
            Poll::Ready(Some(Ok(frame.into_data().expect("data frame"))))
        }
    }
}

fn release(held: &mut VecDeque<bytes::Bytes>, sched: Sched, tick: &mut usize) {
    match sched {
        Sched::Fifo => {
            held.pop_front();
        }
        Sched::Lifo => {
            held.pop_back();
        }
        Sched::Interleaved => {
            if *tick & 1 == 0 {
                held.pop_front();
            } else {
                held.pop_back();
            }
            *tick += 1;
        }
    }
}

fn park_until(park: &Park) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if park.woke.swap(false, Ordering::SeqCst) {
            return;
        }
        let now = Instant::now();
        if now >= deadline {
            panic!("timed out waiting for a streaming body");
        }
        std::thread::park_timeout(deadline - now);
    }
}

fn drive(
    ser: &BodySerializer,
    body: &mut JsonBody,
    buffer_size: usize,
    buffer_count: usize,
    sched: Sched,
) -> Vec<u8> {
    let park = Arc::new(Park {
        thread: std::thread::current(),
        woke: AtomicBool::new(false),
    });
    let waker = Waker::from(Arc::clone(&park));
    let mut out = Vec::new();
    let mut held = VecDeque::new();
    let mut tick = 0usize;
    let mut spins = 0u32;
    loop {
        spins += 1;
        assert!(spins < 1_000_000, "serializer made no progress");
        if !body.is_end_stream() && held.len() == buffer_count {
            park.woke.store(false, Ordering::SeqCst);
            let before = ser.__pending_count();
            match poll_body(body, &waker) {
                Poll::Pending => {
                    assert!(
                        ser.__pending_count() > before,
                        "a full pool must fail to acquire"
                    );
                    release(&mut held, sched, &mut tick);
                }
                other => {
                    panic!("expected Pending while {buffer_count} frames are held, got {other:?}")
                }
            }
        }
        if body.is_end_stream() {
            assert!(matches!(poll_body(body, &waker), Poll::Ready(None)));
            break;
        }
        park.woke.store(false, Ordering::SeqCst);
        let before = ser.__pending_count();
        match poll_body(body, &waker) {
            Poll::Ready(None) => {
                assert!(!out.is_empty(), "json body produced no bytes");
                break;
            }
            Poll::Ready(Some(Err(err))) => panic!("stream error: {err}"),
            Poll::Ready(Some(Ok(bytes))) => {
                accept(&mut out, &mut held, body, bytes, buffer_size);
                spins = 0;
            }
            Poll::Pending => {
                if ser.__pending_count() > before {
                    assert!(!held.is_empty(), "pool empty with no frames held");
                    release(&mut held, sched, &mut tick);
                    continue;
                }
                park_until(&park);
            }
        }
    }
    drop(held);
    out
}

fn accept(
    out: &mut Vec<u8>,
    held: &mut VecDeque<bytes::Bytes>,
    body: &JsonBody,
    bytes: bytes::Bytes,
    buffer_size: usize,
) {
    assert!(!bytes.is_empty(), "empty frame");
    if !body.is_end_stream() {
        assert_eq!(
            bytes.len(),
            buffer_size,
            "non-final frame len {} != {buffer_size}",
            bytes.len()
        );
    }
    out.extend_from_slice(&bytes);
    held.push_back(bytes);
}

fn check<T>(value: T, buffer_size: usize, buffer_count: usize, sched: Sched, sized: bool)
where
    T: Serialize + Send + 'static,
{
    let expected = json::to_string(&value);
    assert_eq!(serialized_len(&value), expected.len() as u64);
    let ser = BodySerializer::builder()
        .buffer_count(buffer_count)
        .buffer_size(buffer_size)
        .build();
    let mut body = if sized {
        ser.to_sized_http_body(value)
    } else {
        ser.to_http_body(value)
    };
    let got = drive(&ser, &mut body, buffer_size, buffer_count, sched);
    assert_eq!(got, expected.as_bytes());
    serde_json::from_slice::<serde_json::Value>(&got).unwrap_or_else(|err| {
        panic!(
            "serde_json rejected the stream ({err}): {}",
            String::from_utf8_lossy(&got)
        )
    });
}

#[test]
fn tiny_frames_cross_real_threads() {
    for buffer_size in [1usize, 7] {
        check(
            FuzzValue::Str("hi\"\\".into()),
            buffer_size,
            2,
            Sched::Fifo,
            false,
        );
        check(gen::sample_doc(), buffer_size, 2, Sched::Lifo, true);
        check(
            gen::nested_array(8),
            buffer_size,
            1,
            Sched::Interleaved,
            false,
        );
    }
}

#[test]
fn long_strings_use_large_buffers() {
    for buffer_size in LONG_BUFFERS {
        let text = gen::long_text(100 * 1024);
        check(
            FuzzValue::Str(text.clone()),
            buffer_size,
            2,
            Sched::Fifo,
            false,
        );
        check(
            FuzzValue::Map(vec![("k".into(), FuzzValue::Str(text))]),
            buffer_size,
            2,
            Sched::Lifo,
            true,
        );
        check(
            FuzzValue::Map(vec![(gen::long_text(100 * 1024), FuzzValue::Null)]),
            buffer_size,
            1,
            Sched::Interleaved,
            false,
        );
    }
    for buffer_size in [4096usize, 32768] {
        let text = gen::long_text(1024 * 1024);
        check(
            FuzzValue::Str(text.clone()),
            buffer_size,
            2,
            Sched::Fifo,
            true,
        );
        check(
            FuzzValue::Map(vec![(text, FuzzValue::U64(1))]),
            buffer_size,
            4,
            Sched::Interleaved,
            false,
        );
    }
}

#[test]
fn arbtest_pairs_shape_with_buffer_size() {
    // Do not call `.budget()`: `ARBTEST_BUDGET_MS` must be able to extend the run.
    arbtest::arbtest(|u| {
        let buffer_count = u.int_in_range(1..=4)?;
        let sized = u.arbitrary::<bool>()?;
        let sched = match u.int_in_range(0..=2)? {
            0 => Sched::Fifo,
            1 => Sched::Lifo,
            _ => Sched::Interleaved,
        };
        let len = u.int_in_range(1024..=8192)?;
        let text = gen::long_text(len);
        let buffer_size = *u.choose(&LONG_BUFFERS)?;
        if u.arbitrary::<bool>()? {
            check(
                FuzzValue::Str(text),
                buffer_size,
                buffer_count,
                sched,
                sized,
            );
        } else {
            check(
                FuzzValue::Map(vec![(text, FuzzValue::Null)]),
                buffer_size,
                buffer_count,
                sched,
                sized,
            );
        }
        Ok(())
    });
}
