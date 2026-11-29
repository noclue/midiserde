//! Drain `BodySerializer::to_http_body` and print throughput.
//!
//! One serializer per run, with 32 buffers of 32 KiB, so a run that reports
//! `pending=0` never waited on the pool. Each body is a spawned task on a
//! multi-thread runtime. A frame is dropped before the next poll.
//!
//! `STREAM_WORKERS`, when set to an integer, is `BodySerializerBuilder::worker_count`.
//! Unset uses the process-wide shared pool.

use std::future::poll_fn;
use std::pin::Pin;
use std::time::{Duration, Instant};

use bytes::Bytes;
use http_body::Body;
use midiserde::reqwest::{serialized_len, BodySerializer};

const BUFFER_COUNT: usize = 32;
const BUFFER_SIZE: usize = 32 * 1024;
const TARGET_BYTES: u64 = 50 * 1024 * 1024;
const STRING_LEN: usize = 1024;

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
    });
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
