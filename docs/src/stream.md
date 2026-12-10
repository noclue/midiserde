# Streaming JSON over HTTP

`midiserde::stream` writes a `Serialize` value into an `http_body::Body` in fixed-size chunks while the transport sends them. Each body keeps at most `buffer_count × buffer_size` of that serialized output alive at once. The default is 2 × 32 KiB, which is 64 KiB, whatever the document's size.

This chapter is for async transports. For blocking clients and servers (ureq, tiny_http, anything that takes `std::io::Read`), see [Blocking streaming](./blocking.md). It needs no worker thread and no `Send`.

## Why stream

Some payloads are large because of what they are: a dump of a large configuration, a configuration backup, a database export, the desired state of a fleet, the actual state of that fleet. Sending or serving them is where memory blows up.

`json::to_string`, and `serde_json::to_vec`, build the whole document before the first byte goes out. Writing 1 GiB of JSON costs about 1.00 GiB of extra heap, for every request that does it. Ten users downloading such a document at once need about 10 GiB more, on top of the value itself.

`stream` keeps the serialized output in a few fixed chunks. Each transfer is limited to 64 KiB of those buffers while it is live. The 64 KiB is that output, not the value. If the catalog is already a 1 GiB structure in memory, it is still there. Streaming removes the second copy. Ten downloads can share one value, `Shared(Arc::clone(&catalog))`, so the catalog is held once. A value whose `Serialize` produces items as it goes, a row at a time, needs no full copy at all. Per-body overhead beyond the chunks, the task and its channels and one box per nesting level, is several KiB more.

`serde_json::to_writer` can already write to an `io::Write`. Connecting that to an async HTTP body takes a thread and a channel. This module is that packaging, with the buffer limit per body.

The figures below were measured on an Apple M5 (Mac17,2), 10 cores, 32 GiB RAM, from `midiserde_examples/examples/stream_memory.rs`. The default-size command is `cargo run -p midiserde_examples --release --example stream_memory`. It was run three times and the four rows were identical each time. The 1 GiB command is `STREAM_MEMORY_MIB=1024 cargo run -p midiserde_examples --release --example stream_memory`, run once. "Peak over start" is bytes above the live heap at the start of that one measurement. The value, when it is a `Vec` built up front, is already in that baseline.

JSON of about 100 MiB (104,856,701 bytes):

| Value | Way | Peak over start |
|---|---|---|
| In memory, `Shared` | `json::to_string` | 134,479,984 bytes (128.25 MiB) |
| In memory, `Shared` | drained `to_body` | 216,848 bytes (211.8 KiB) |
| Generated, one record at a time | `json::to_string` | 134,481,024 bytes (128.25 MiB) |
| Generated, one record at a time | drained `to_body` | 42,208 bytes (41.2 KiB) |

The same shapes at about 1 GiB (1,073,740,825 bytes):

| Value | Way | Peak over start |
|---|---|---|
| In memory, `Shared` | `json::to_string` | 1,075,839,088 bytes (1026.00 MiB) |
| In memory, `Shared` | drained `to_body` | 216,848 bytes (211.8 KiB) |
| Generated, one record at a time | `json::to_string` | 1,075,840,128 bytes (1026.00 MiB) |
| Generated, one record at a time | drained `to_body` | 42,208 bytes (41.2 KiB) |

The string peak is the `String`'s capacity. It grows by doubling and keeps that capacity, so a document of about 100 MiB finishes in a 128 MiB buffer (128.25 MiB with the other allocations of that call). A document of about 1 GiB fills the next doubling, and the peak is 1026.00 MiB, about 1.00 GiB. The in-memory stream row is the first body in the process, so its 212 KiB includes starting the shared worker pool. The generated stream row is a later body: 41 KiB, under the 64 KiB output-buffer cap, and it still includes the worker's channels, the task, and the one record the iterator currently holds. The run does not include transport buffers, sockets, or the `Content-Length` pass.

## Quick start

```toml
midiserde = { version = "0.1", features = ["stream"] }
```

The feature needs Rust 1.85. It does not build on `wasm32`. Use `blocking` there.

A server keeps one `BodySerializer` in application state and clones it into each handler. The clone shares settings and worker threads. `GET /products` is chunked. `GET /products/sized` has a `Content-Length`. Both set `Content-Type`.

```rust,ignore
{{#include ../../midiserde_examples/examples/stream_axum.rs:handler}}
```

A client builds one serializer and uploads through it. The library sets no timeouts, so the application does.

```rust,ignore
{{#include ../../midiserde_examples/examples/stream_reqwest.rs:serializer}}
```

One upload is chunked, one is sized, and four run at the same time from clones of that serializer. The receiver in the example buffers the body only so the example can print a count. The upload helper is in the same snippet.

```rust,ignore
{{#include ../../midiserde_examples/examples/stream_reqwest.rs:upload}}
```

The examples talk to `127.0.0.1` with reqwest's default features off, so there is no TLS. A real client normally keeps reqwest's default features. Run them with:

```text
cargo run -p midiserde_examples --example stream_axum
cargo run -p midiserde_examples --example stream_reqwest
cargo run -p midiserde_examples --release --example stream_memory
```

## How it works

```text
transport thread                          worker thread
      |                                        |
      |  poll JsonBody                         |  producer, pinned
      |  ---- empty chunk ------------------>  |
      |                                        |  fill that chunk
      |  <---- filled chunk ------------------ |
      |  frame goes out on the transport       |
      |  drop the frame: the slot is free      |
```

The transport polls `JsonBody` on whatever thread it uses. `JsonBody` sends an empty chunk to one producer, and that producer stays on a worker thread for the life of the body. The producer fills the chunk and sends it back. The frame that wraps the filled chunk is what the transport writes. When the transport drops the frame, that chunk's slot is free and the body may fill another. Each chunk is a new allocation. Nothing is reused.

**Demand-driven.** Nothing is serialized until the transport asks for the next frame. A slow peer slows serialization. The unread tail does not pile up as JSON text.

**One limit per body.** At most `buffer_count` chunks are alive for that body. A body that holds all of them waits until one is dropped. Another body has its own chunks and is not stuck behind the first.

**Why a worker thread.** The value's `Serialize` and `Drop` run on the worker, so the iterators `Serialize` builds do not have to be `Send`. By default every serializer and every one-shot function shares one process-wide pool.

## Chunked or sized

| | Chunked, `to_body` | Sized, `to_sized_body` |
|---|---|---|
| Framing | No exact size hint. HTTP/1.1 sends it chunked. | Exact size hint. The transport sets `Content-Length`. |
| When | The peer can read a chunked body. | The peer requires `Content-Length` (some object stores and proxies), or you want a length check. |
| Cost | The value is walked once. | The value is walked twice. `skip_serializing_if` and `with` adapters run twice. |
| If the JSON length changes | Not checked. | The stream ends with `StreamError::LengthMismatch` instead of the chunk that would break `Content-Length`. A change that keeps the same length is not detected. |

The length pass and the stream of a sized body run on different threads. A panic during the length pass still reaches the caller. A panic while streaming becomes `StreamError::SerializerStopped` on the body.

## The value must not change while it is written

A body makes two assumptions about the value it streams. Breaking either one is a bug in the calling code, and midiserde does not try to recover from it.

**The value does not change while the body is written.** Writing lasts as long as the transfer. With a slow peer that can be minutes, not the milliseconds `json::to_string` takes. If another thread changes the value during that time through a `Mutex`, an `RwLock` or an atomic, the JSON mixes data from before and after the change. It can be valid JSON of the right length and still describe a state that never existed. Nothing detects this.

**Serializing the value again produces the same bytes.** A sized body walks the value once to compute `Content-Length` and again to stream it. A `Serialize` that reads the clock, draws a random number or runs a query again breaks this. So do `skip_serializing_if` and `with` adapters whose answers change between calls.

When a sized body's second pass comes out a different length, the body ends with `StreamError::LengthMismatch` instead of the chunk that would break `Content-Length`, whether the output is too long or too short. The peer sees an incomplete transfer, never a complete body carrying the wrong JSON. This is reported as an error rather than a panic, so one bad value fails one transfer instead of the process, but it always means the contract was broken. Its message says so. A change that keeps the length the same is not detected, and a chunked body, which walks the value only once, checks nothing.

For data that other threads update, stream a snapshot that cannot change:

- **Plain data.** A value moved into the body cannot be changed by anyone else, so it needs nothing.
- **A shared snapshot (recommended).** Writers replace an `Arc<T>` instead of changing it in place, for example through `RwLock<Arc<T>>` held only long enough to clone the `Arc`. The body streams `Shared(snapshot)`, and writers never wait for a transfer.
- **Not a lock per element.** Taking a lock inside `Serialize` for each item gives each item its own moment in time, which produces exactly the mixed JSON described above.

## Configuration

Build one `BodySerializer` when the application starts, keep it in state, and clone it per request. The one-shot functions `to_body` and `to_sized_body` use the defaults and the shared pool, which is the right call when every setting stays at the default.

| Setting | Default | What it bounds | When to change it |
|---|---|---|---|
| `buffer_count` | 2 | Live chunks of one body | 2 is enough when the transport drops each frame after writing it. More lets a transport queue more, and raises what a stalled peer can hold. |
| `buffer_size` | 32 KiB | Bytes in each new chunk, so the size of each frame | Larger means fewer frames and fewer handoffs to the worker, and more memory per body. It does not change poll latency: the worker fills chunks, and `poll_frame` only passes them along. |
| `worker_count` | Shared pool, at most 4 | Threads for this serializer only | Set it when some values are slow to serialize or drop, so they do not delay bodies on the shared pool. |

Synchronous I/O inside `Serialize`, such as reading rows from a file or database, stalls every other body on that worker. Give that serializer its own workers.

## Memory and backpressure

The per-body bound is `buffer_count × buffer_size` of serialized output, 64 KiB by default, plus several KiB for the task, its channels, and one `Box` per nesting level. There is no total limit. The total grows with the number of bodies, and with buffers that outlive their bodies. The application owns concurrency, timeouts, cancellation, and the memory those add up to.

`send()` returns when the response headers arrive. The connection keeps running after that. On a stalled connection, where the server stops reading and leaves the socket open, the transport can keep the body's buffers and, if the last chunk has not been produced, the value. A client that stops reading a server response does the same. The value may be far larger than the buffers. Limiting only the requests in flight does not limit memory. This was observed with hyper over plain HTTP/1.1. HTTP/2 and TLS were not tested.

## What the body expects from its consumer

A body has a fixed number of buffers: `buffer_count` chunks, two by default. The document usually needs many more chunks than that. A 1 GiB document is about 32,000 frames of 32 KiB, sent through the same two slots. That works only if whoever reads the body hands each frame back by dropping it once its bytes are handled. Then the body can fill the next chunk. A consumer that keeps every frame until the end never gets past `buffer_count` frames. It does not fail. It waits forever, because only a dropped frame wakes the body.

The HTTP stacks this module is written for behave that way. hyper sits under both axum and reqwest. It asks the body for a frame only when its write buffer has room. It keeps a frame only until the bytes are written to the socket, and then drops it. While it waits for the next frame it keeps flushing what it already has, which frees more slots. Its write queue holds at most 16 frames and about 400 KiB. A slow peer therefore holds a frame or two for a while and then lets go. A peer that stops reading holds them until the connection ends, as described above. reqwest passes a streaming body straight to hyper without keeping a copy for retries, and axum hands a response body to hyper the same way. This was read from hyper 1.13, reqwest 0.13 and axum 0.8.

The consumers that do not let go are the ones that read a whole body into memory in the same process:

- `axum::body::to_bytes`, which is `http_body_util::Limited` plus `collect`.
- `http_body_util::BodyExt::collect`, which keeps every frame in a list until the end.
- Middleware or tower layers that buffer a whole response or request body, for example to log it, sign it or retry it.

They hang once the JSON is larger than `buffer_count × buffer_size`, 64 KiB by default. Below that size they work, so a small test can pass while production-sized data hangs.

This is not a problem for the side that receives over a network. A server that reads an upload with `Json`, `Bytes` or `to_bytes` collects hyper's own incoming buffers, on the far side of the socket. The client's hyper has already written and dropped our frames. The `stream_reqwest` example does exactly that.

It comes up in handler tests, where the response body is read in the same process. Read the body frame by frame, copy each frame, and drop it before you ask for the next:

```rust,ignore
use http_body_util::BodyExt;

async fn read_all(mut body: axum::body::Body) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(frame) = body.frame().await {
        if let Ok(data) = frame.unwrap().into_data() {
            out.extend_from_slice(&data);
        } // `data` drops here, and the body can fill its next chunk.
    }
    out
}
```

Raising `buffer_count` only moves the threshold, and it raises what every stalled connection can hold, so it is not the fix. A consumer of your own, such as a proxy, a body wrapper or a custom transport, should hold the same line hyper does: keep a bounded number of frames, and drop each one once its bytes are handled.

## Errors

`StreamError::SerializerStopped` means the producer ended early: `Serialize` panicked, or its worker stopped. The panic message goes to the panic hook. The error carries no cause.

`StreamError::LengthMismatch` means a sized body's second pass wrote a different number of bytes than the length pass: the value [changed while it was written](#the-value-must-not-change-while-it-is-written), or did not serialize to the same bytes twice.

A chunked body that fails sends no final chunk, so the peer sees a cut-off body. A sized body that fails falls short of its `Content-Length`. Either way the transport reports an error and the transfer fails.

A reqwest caller sees an upload failure from `send()` only while that upload is still in progress. If the server responds before reading the whole body, `send()` returns and the failure happens afterward, so it is never reported. A failure while reading a response still comes from `bytes` or `text`. The caller does not receive a complete JSON document.

An axum handler that returned the `JsonBody` has already finished. The failure happens while the server writes the response. The handler's `Result` does not observe it. The client sees the failed transfer.

## Caveats

The details are in the [module docs](https://docs.rs/midiserde/latest/midiserde/stream/index.html#threads-and-runtime).

- The caller's thread-locals and tracing span are not on the worker.
- The worker has its own Tokio runtime. `Handle::current()` and `tokio::spawn` use that runtime, and `block_on` panics there. Do not spawn work from `Serialize`, and do not wait there for another streaming body.
- `Drop` runs on the worker, including when the body is dropped unread. The worker stack is Rust's default for spawned threads, normally 2 MiB, which `LocalPoolHandle` cannot change. `RUST_MIN_STACK`, set before the process starts, changes it. A value that drops safely on the main thread can overflow a worker stack and abort the process.
- The library starts background threads and never joins them. Do not use these types after `fork()`: the child has no worker threads, and a body can stay pending.
- There is no `wasm32` support, because the workers are operating-system threads. A crate that also targets `wasm32` enables `stream` only for other targets, in a `cfg(not(target_arch = "wasm32"))` dependency table. The crate's feature resolver must be version 2 or later, which is the default for edition 2021.
- `!Send` values, the caller's thread-locals and `Drop` on the caller's thread: use [`blocking`](./blocking.md) instead. It runs `Serialize` inside `read`, on the caller's thread.
- The feature requires Rust 1.85. `cargo +1.85 check -p midiserde --features stream` passes.

## Performance

`examples/stream_throughput.rs` measures serialization and the handoff of chunks, not the network. One serializer allows each body 32 live chunks of 32 KiB. Each body runs as its own task, and each frame is dropped before the next poll, so a body uses one chunk at a time. The 32 is there so runs stay comparable with earlier ones, where bodies shared a pool of chunks.

Run it with:

```text
cargo run -p midiserde --release --example stream_throughput --features stream
```

This run is the same machine as the memory figures, Apple M5 (Mac17,2), 10 cores, 32 GiB RAM, from `midiserde/examples/stream_throughput.rs`, `STREAM_WORKERS` unset so the shared pool is used. `equal` is 16 copies of one payload, streamed together. `mixed` is a few large bodies and many small ones. `small` is 10,000 bodies of 1 KiB, at most 16 in flight.

| Kind | Shape | Bodies | Bytes | Wall | Throughput |
|---|---|---|---|---|---|
| strings | single | 1 | 52,428,351 | 39.0 ms | 1,281 MiB/s |
| strings | equal | 16 | 838,853,616 | 110.0 ms | 7,274 MiB/s |
| strings | mixed | 16 | 53,473,852 | 52.7 ms | 967 MiB/s |
| numbers | single | 1 | 61,566,567 | 111.5 ms | 526 MiB/s |
| numbers | equal | 16 | 985,065,072 | 424.3 ms | 2,214 MiB/s |
| numbers | mixed | 16 | 60,855,712 | 55.2 ms | 1,051 MiB/s |
| strings | small | 10,000 | 10,240,000 | 23.3 ms | 419 MiB/s |

The small run also did 428,956 bodies/s, with 19.00 allocations and 38,417 requested bytes per body, counted from the first spawn to the last join. A `realloc` counts as one allocation of its new size. These numbers are not a comparison with building a `String`. The measurements at the top of this chapter are that comparison.
