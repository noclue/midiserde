//! Drain `BodySerializer::to_http_body` and print throughput.
//!
//! One serializer per run, allowing each body 32 buffers of 32 KiB. Each body
//! is a spawned task on a multi-thread runtime. A frame is dropped before the
//! next poll, so a body uses one buffer and never comes near that limit. A run
//! that reports `pending=0` never waited for a buffer. The 32 is kept so that
//! runs compare with earlier ones, where the serializer's bodies shared one
//! pool and 32 stopped it from being a bottleneck. This harness measures
//! handoff and allocation cost, not how a transport uses several buffers.
//!
//! The `small` run measures many short bodies: 10,000 of 1 KiB, split among 16
//! tasks that each build and drain one body at a time. It also reports heap
//! allocations and bytes requested per body, counted from the first spawn to
//! the last join by the global allocator below. A `realloc` counts as one
//! allocation of its new size. The counter is installed for every run.
//!
//! `STREAM_WORKERS`, when set to an integer, is `BodySerializerBuilder::worker_count`.
//! Unset uses the process-wide shared worker pool.

use std::alloc::{GlobalAlloc, Layout, System};
use std::future::poll_fn;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use bytes::Bytes;
use http_body::Body;
use midiserde::reqwest::{serialized_len, BodySerializer};

const BUFFER_COUNT: usize = 32;
const BUFFER_SIZE: usize = 32 * 1024;
const TARGET_BYTES: u64 = 50 * 1024 * 1024;
const STRING_LEN: usize = 1024;
const SMALL_BODIES: usize = 10_000;
const SMALL_TASKS: usize = 16;
/// `["` + this many bytes + `"]` is 1,024 bytes of JSON.
const SMALL_STRING_LEN: usize = 1020;

struct CountingAllocator;

static ALLOCATIONS: AtomicU64 = AtomicU64::new(0);
static REQUESTED_BYTES: AtomicU64 = AtomicU64::new(0);

fn count_allocation(size: usize) {
    ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
    REQUESTED_BYTES.fetch_add(size as u64, Ordering::Relaxed);
}

// SAFETY: every method forwards its arguments unchanged to `System`.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count_allocation(layout.size());
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        count_allocation(layout.size());
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        count_allocation(new_size);
        unsafe { System.realloc(ptr, layout, new_size) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOC: CountingAllocator = CountingAllocator;

// Concrete payload types only, so this example compiles against both the
// earlier method bound and `Serialize + Send`.
macro_rules! measure {
    ($kind:literal, $shape:literal, $payloads:expr) => {{
        async {
            let payloads = $payloads;
            let expected: u64 = payloads.iter().map(serialized_len).sum();
            let serializer = fresh_serializer();
            let mut tasks = Vec::with_capacity(payloads.len());
            let wall_start = Instant::now();
            for (index, payload) in payloads.into_iter().enumerate() {
                let serializer = serializer.clone();
                tasks.push(tokio::spawn(async move {
                    let started = Instant::now();
                    let body = serializer.to_http_body(payload);
                    let bytes = drain(body).await;
                    (index, bytes, started.elapsed())
                }));
            }
            let mut rows = Vec::with_capacity(tasks.len());
            for task in tasks {
                rows.push(task.await.expect("consumer task"));
            }
            let wall = wall_start.elapsed();
            let pending = serializer.__pending_count();
            let total: u64 = rows.iter().map(|(_, bytes, _)| bytes).sum();
            assert_eq!(total, expected, "{} drained a different length", $kind);
            assert_eq!(
                pending, 0,
                "{} waited for a buffer ({} acquires returned Pending)",
                $kind, pending
            );
            rows.sort_by_key(|(index, _, _)| *index);
            let mib_s = mib_per_sec(total, wall);
            println!(
                "stream kind={} shape={} bodies={} bytes={} wall_ms={:.3} mib_s={mib_s:.2} pending={pending}",
                $kind,
                $shape,
                rows.len(),
                total,
                wall.as_secs_f64() * 1000.0,
            );
            for (index, bytes, elapsed) in rows {
                println!(
                    "  body={index} bytes={bytes} ms={:.3}",
                    elapsed.as_secs_f64() * 1000.0
                );
            }
        }
    }};
}

fn main() {
    let cores = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);
    let workers = std::env::var("STREAM_WORKERS").ok();
    println!("cores={cores}");
    match &workers {
        Some(value) => println!("stream_workers={value}"),
        None => println!("stream_workers=unset"),
    }

    let strings = string_payload(TARGET_BYTES);
    let numbers = number_payload(TARGET_BYTES);
    println!(
        "payload strings bytes={} items={}",
        serialized_len(&strings),
        strings.len()
    );
    println!(
        "payload numbers bytes={} items={}",
        serialized_len(&numbers),
        numbers.len()
    );

    let equal_strings = vec![strings.clone(); 16];
    let mixed_strings = mixed_strings();
    let equal_numbers = vec![numbers.clone(); 16];
    let mixed_numbers = mixed_numbers();

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(cores)
        .build()
        .expect("multi-thread runtime");
    rt.block_on(async move {
        measure!("strings", "single", vec![strings]).await;
        measure!("strings", "equal", equal_strings).await;
        measure!("strings", "mixed", mixed_strings).await;
        measure!("numbers", "single", vec![numbers]).await;
        measure!("numbers", "equal", equal_numbers).await;
        measure!("numbers", "mixed", mixed_numbers).await;
        measure_small().await;
    });
}

/// Many short bodies, with at most `SMALL_TASKS` in flight. Not `measure!`,
/// which spawns every body at once.
async fn measure_small() {
    let mut lists: Vec<Vec<Vec<String>>> = (0..SMALL_TASKS)
        .map(|_| Vec::with_capacity(SMALL_BODIES / SMALL_TASKS))
        .collect();
    for index in 0..SMALL_BODIES {
        lists[index % SMALL_TASKS].push(vec!["a".repeat(SMALL_STRING_LEN)]);
    }
    let expected: u64 = lists.iter().flatten().map(serialized_len).sum();
    let serializer = fresh_serializer();
    let mut tasks = Vec::with_capacity(SMALL_TASKS);

    let allocations_start = ALLOCATIONS.load(Ordering::Relaxed);
    let requested_start = REQUESTED_BYTES.load(Ordering::Relaxed);
    let wall_start = Instant::now();
    for payloads in lists {
        let serializer = serializer.clone();
        tasks.push(tokio::spawn(async move {
            let mut total = 0u64;
            for payload in payloads {
                total += drain(serializer.to_http_body(payload)).await;
            }
            total
        }));
    }
    let mut total = 0u64;
    for task in tasks {
        total += task.await.expect("consumer task");
    }
    let wall = wall_start.elapsed();
    let allocations = ALLOCATIONS.load(Ordering::Relaxed) - allocations_start;
    let requested = REQUESTED_BYTES.load(Ordering::Relaxed) - requested_start;

    let pending = serializer.__pending_count();
    assert_eq!(total, expected, "small drained a different length");
    assert_eq!(
        pending, 0,
        "small waited for a buffer ({pending} acquires returned Pending)"
    );
    let bodies = SMALL_BODIES as f64;
    println!(
        "stream kind=strings shape=small bodies={SMALL_BODIES} bytes={total} wall_ms={:.3} \
         bodies_s={:.0} mib_s={:.2} pending={pending} allocs_per_body={:.2} \
         requested_bytes_per_body={:.0}",
        wall.as_secs_f64() * 1000.0,
        bodies / wall.as_secs_f64(),
        mib_per_sec(total, wall),
        allocations as f64 / bodies,
        requested as f64 / bodies,
    );
}

fn fresh_serializer() -> BodySerializer {
    let mut builder = BodySerializer::builder()
        .buffer_count(BUFFER_COUNT)
        .buffer_size(BUFFER_SIZE);
    if let Ok(value) = std::env::var("STREAM_WORKERS") {
        if !value.is_empty() {
            let count: usize = value.parse().expect("STREAM_WORKERS must be an integer");
            builder = builder.worker_count(count);
        }
    }
    builder.build()
}

fn string_payload(target: u64) -> Vec<String> {
    let piece = "a".repeat(STRING_LEN);
    // `[` + `"piece",` * (n - 1) + `"piece"` + `]` = n * (len + 3) + 1
    let per = (STRING_LEN + 3) as u64;
    let n = ((target.saturating_sub(1)) / per).max(1) as usize;
    vec![piece; n]
}

fn number_at(index: usize) -> f64 {
    (index as f64) * 0.123456789 + 1.0
}

fn number_payload(target: u64) -> Vec<f64> {
    let probe: Vec<f64> = (0..4096).map(number_at).collect();
    let probe_len = serialized_len(&probe).max(1);
    let n = ((target as u128) * (probe.len() as u128) / (probe_len as u128)).max(1) as usize;
    (0..n).map(number_at).collect()
}

fn mixed_strings() -> Vec<Vec<String>> {
    // A few large, then many small. Sizes are JSON byte targets.
    let targets = [
        20 * 1024 * 1024,
        20 * 1024 * 1024,
        4 * 1024 * 1024,
        4 * 1024 * 1024,
        256 * 1024,
        256 * 1024,
        256 * 1024,
        256 * 1024,
        256 * 1024,
        256 * 1024,
        256 * 1024,
        256 * 1024,
        256 * 1024,
        256 * 1024,
        256 * 1024,
        256 * 1024,
    ];
    targets.into_iter().map(string_payload).collect()
}

fn mixed_numbers() -> Vec<Vec<f64>> {
    let targets = [
        20 * 1024 * 1024,
        20 * 1024 * 1024,
        4 * 1024 * 1024,
        4 * 1024 * 1024,
        256 * 1024,
        256 * 1024,
        256 * 1024,
        256 * 1024,
        256 * 1024,
        256 * 1024,
        256 * 1024,
        256 * 1024,
        256 * 1024,
        256 * 1024,
        256 * 1024,
        256 * 1024,
    ];
    targets.into_iter().map(number_payload).collect()
}

async fn drain<B>(mut body: B) -> u64
where
    B: Body<Data = Bytes> + Unpin,
    B::Error: std::fmt::Display,
{
    let mut total = 0u64;
    loop {
        let polled = poll_fn(|cx| Pin::new(&mut body).poll_frame(cx)).await;
        match polled {
            Some(Ok(frame)) => {
                let data = frame.into_data().unwrap_or_else(|frame| {
                    panic!("streaming body yielded a non-data frame: {frame:?}")
                });
                let n = data.len() as u64;
                // Drop this frame before asking for the next one.
                drop(data);
                total += n;
            }
            Some(Err(err)) => panic!("streaming body failed: {err}"),
            None => return total,
        }
    }
}

fn mib_per_sec(bytes: u64, elapsed: Duration) -> f64 {
    let secs = elapsed.as_secs_f64();
    if secs == 0.0 {
        return 0.0;
    }
    (bytes as f64 / secs) / (1024.0 * 1024.0)
}
