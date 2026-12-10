//! Peak heap of `json::to_string` against a drained `stream::to_body`.
//!
//! `STREAM_MEMORY_MIB` is the JSON size in MiB (default 100, a positive integer).
//! A real client normally keeps reqwest's default features. This example does not
//! speak HTTP. Not shown: transport buffers, sockets, and the `Content-Length`
//! pass. The streaming peak includes the worker's channels and task.
//!
//! Run: `cargo run -p midiserde_examples --release --example stream_memory`

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use http_body_util::BodyExt;
use midiserde::stream::{serialized_len, to_body, JsonBody};
use midiserde::{json, Shared};
use miniserde::ser::{Fragment, Seq, Serialize};

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

struct TrackingAllocator;
fn grow(size: usize) {
    let now = LIVE.fetch_add(size, Ordering::Relaxed) + size;
    PEAK.fetch_max(now, Ordering::Relaxed);
}
fn shrink(size: usize) {
    LIVE.try_update(Ordering::Relaxed, Ordering::Relaxed, |live| {
        Some(live.saturating_sub(size))
    })
    .ok();
}

unsafe impl GlobalAlloc for TrackingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            grow(layout.size());
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
        shrink(layout.size());
    }

    // Forward to the system allocator and count only the change in size.
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let new_ptr = unsafe { System.realloc(ptr, layout, new_size) };
        if !new_ptr.is_null() {
            let old = layout.size();
            if new_size > old {
                grow(new_size - old);
            } else if new_size < old {
                shrink(old - new_size);
            }
        }
        new_ptr
    }
}

#[global_allocator]
static ALLOC: TrackingAllocator = TrackingAllocator;
const ITEM: usize = 1024;

struct Generated(usize);
struct GenSeq {
    left: usize,
    current: String,
}

impl Serialize for Generated {
    fn begin(&self) -> Fragment<'_> {
        Fragment::Seq(Box::new(GenSeq {
            left: self.0,
            current: String::new(),
        }))
    }
}
impl Seq for GenSeq {
    fn next(&mut self) -> Option<&dyn Serialize> {
        self.left = self.left.checked_sub(1)?;
        self.current.clear();
        self.current.extend(std::iter::repeat_n('a', ITEM));
        Some(&self.current)
    }
}
fn json_len(count: usize) -> u64 {
    count as u64 * (ITEM as u64 + 3) + 1
}
fn target_mib() -> u64 {
    let Ok(value) = std::env::var("STREAM_MEMORY_MIB") else {
        return 100;
    };
    match value.parse::<u64>() {
        Ok(mib) if mib > 0 => mib,
        _ => panic!("STREAM_MEMORY_MIB must be a positive integer, got {value:?}"),
    }
}
fn begin() -> usize {
    let start = LIVE.load(Ordering::Relaxed);
    PEAK.store(start, Ordering::Relaxed);
    start
}
fn report(kind: &str, way: &str, json_bytes: u64, start: usize) {
    let over = PEAK.load(Ordering::Relaxed).saturating_sub(start);
    println!(
        "kind={kind} way={way} json_bytes={json_bytes} peak_over={over} peak_kib={:.1} peak_mib={:.2}",
        over as f64 / 1024.0,
        over as f64 / (1024.0 * 1024.0),
    );
}
async fn drain(mut body: JsonBody) -> u64 {
    let mut total = 0u64;
    while let Some(frame) = body.frame().await {
        total += frame.expect("stream").into_data().expect("data").len() as u64;
    }
    total
}
#[tokio::main]
async fn main() {
    let mib = target_mib();
    let count = ((mib * 1024 * 1024 - 1) / (ITEM as u64 + 3)).max(1) as usize;
    let expected = json_len(count);
    println!("target_mib={mib} items={count} json_bytes={expected}");
    let value = Arc::new(vec!["a".repeat(ITEM); count]);
    assert_eq!(serialized_len(value.as_slice()), expected);
    let start = begin();
    assert_eq!(json::to_string(&*value).len() as u64, expected);
    report("in_memory", "to_string", expected, start);
    let start = begin();
    assert_eq!(drain(to_body(Shared(Arc::clone(&value)))).await, expected);
    report("in_memory", "stream", expected, start);
    // Wait until the worker has dropped its clone, then free the Vec here.
    while Arc::strong_count(&value) != 1 {
        std::thread::yield_now();
    }
    drop(value);
    let generated = Generated(count);
    assert_eq!(serialized_len(&generated), expected);
    let start = begin();
    assert_eq!(json::to_string(&generated).len() as u64, expected);
    report("generated", "to_string", expected, start);
    let start = begin();
    assert_eq!(drain(to_body(generated)).await, expected);
    report("generated", "stream", expected, start);
}
