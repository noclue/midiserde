//! Tiny-frame coverage, polled on one thread with no worker pool.
//!
//! Every test is ignored under Miri. The producer tests in `worker` are the
//! ones Miri has to run.
use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll, Waker};

use http_body::Body as _;
use miniserde::ser::Serialize;

use super::pool::BufferPool;
use super::{serialized_len, JsonBody, StreamError};
use crate::json;

#[path = "../../tests/support/reqwest_fuzz_gen.rs"]
mod gen;

use gen::{Doc, FuzzValue, Sched, TINY_BUFFERS};

fn poll_body(body: &mut JsonBody) -> Poll<Option<Result<bytes::Bytes, StreamError>>> {
    let waker = Waker::noop().clone();
    let mut cx = Context::from_waker(&waker);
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

fn drive(
    pool: &BufferPool,
    body: &mut JsonBody,
    producer: &mut Pin<Box<dyn Future<Output = ()>>>,
    buffer_size: usize,
    buffer_count: usize,
    sched: Sched,
) -> Vec<u8> {
    let waker = Waker::noop().clone();
    let mut cx = Context::from_waker(&waker);
    let mut out = Vec::new();
    let mut held = VecDeque::new();
    let mut tick = 0usize;
    let mut producer_done = false;
    let mut spins = 0u32;
    loop {
        spins += 1;
        assert!(spins < 1_000_000, "serializer made no progress");
        if !body.is_end_stream() && held.len() == buffer_count {
            let before = pool.pending_count();
            match poll_body(body) {
                Poll::Pending => {
                    assert!(
                        pool.pending_count() > before,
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
            assert!(matches!(poll_body(body), Poll::Ready(None)));
            break;
        }
        let before = pool.pending_count();
        match poll_body(body) {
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
                if pool.pending_count() > before {
                    assert!(!held.is_empty(), "pool empty with no frames held");
                    release(&mut held, sched, &mut tick);
                    continue;
                }
                assert!(!producer_done, "body waiting after the producer finished");
                if producer.as_mut().poll(&mut cx).is_ready() {
                    producer_done = true;
                }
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
    T: Serialize + 'static,
{
    let expected = json::to_string(&value);
    let len = serialized_len(&value);
    assert_eq!(len, expected.len() as u64);
    let pool = BufferPool::lazy(buffer_count, buffer_size);
    let (mut body, mut producer) =
        JsonBody::detached(value, std::sync::Arc::clone(&pool), sized.then_some(len));
    let got = drive(
        &pool,
        &mut body,
        &mut producer,
        buffer_size,
        buffer_count,
        sched,
    );
    assert_eq!(got, expected.as_bytes());
    drop(body);
    drop(producer);
    // The driver holds frames until the pool is full, so every frame up to the
    // limit needs its own buffer.
    assert_eq!(
        pool.alloc_count(),
        expected.len().div_ceil(buffer_size).min(buffer_count)
    );
    serde_json::from_slice::<serde_json::Value>(&got).unwrap_or_else(|err| {
        panic!(
            "serde_json rejected the stream ({err}): {}",
            String::from_utf8_lossy(&got)
        )
    });
}

#[test]
#[cfg_attr(miri, ignore)]
fn tiny_buffers_cover_boundaries() {
    let inputs = [
        FuzzValue::U64(0),
        FuzzValue::Null,
        FuzzValue::Str(String::new()),
        FuzzValue::Str("hi".into()),
        FuzzValue::Str(gen::controls()),
        FuzzValue::Str("🦀€".into()),
        FuzzValue::Array(Vec::new()),
        FuzzValue::Map(Vec::new()),
        FuzzValue::Array(vec![FuzzValue::Bool(true), FuzzValue::I64(-2)]),
    ];
    for buffer_size in TINY_BUFFERS {
        for value in &inputs {
            check(value.clone(), buffer_size, 1, Sched::Fifo, false);
            check(value.clone(), buffer_size, 1, Sched::Fifo, true);
        }
        check(
            gen::sample_doc(),
            buffer_size,
            2,
            Sched::Lifo,
            buffer_size & 1 == 0,
        );
    }
}

#[test]
#[cfg_attr(miri, ignore)]
fn deep_containers_at_one_byte_frames() {
    for sized in [false, true] {
        check(gen::nested_array(64), 1, 1, Sched::Fifo, sized);
        check(gen::nested_object(64), 1, 2, Sched::Lifo, sized);
    }
}

#[test]
#[cfg_attr(miri, ignore)]
fn schedules_and_pool_sizes() {
    let value = FuzzValue::Str(gen::controls().repeat(8));
    for buffer_count in 1..=4 {
        for sched in [Sched::Fifo, Sched::Lifo, Sched::Interleaved] {
            for sized in [false, true] {
                check(value.clone(), 1, buffer_count, sched, sized);
                check(value.clone(), 64, buffer_count, sched, sized);
            }
        }
    }
}

#[test]
#[cfg_attr(miri, ignore)]
fn arbtest_pairs_shape_with_tiny_buffers() {
    arbtest::arbtest(|u| {
        let buffer_count = u.int_in_range(1..=4)?;
        let sized = u.arbitrary::<bool>()?;
        let sched = match u.int_in_range(0..=2)? {
            0 => Sched::Fifo,
            1 => Sched::Lifo,
            _ => Sched::Interleaved,
        };
        let buffer_size = *u.choose(&TINY_BUFFERS)?;
        if u.arbitrary::<bool>()? {
            let doc: Doc = u.arbitrary()?;
            check(doc, buffer_size, buffer_count, sched, sized);
        } else {
            let text = gen::arb_string(u, 64)?;
            check(
                FuzzValue::Str(text),
                buffer_size,
                buffer_count,
                sched,
                sized,
            );
        }
        Ok(())
    });
}
