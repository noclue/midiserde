# Streaming large JSON without a second copy

A service we run exports configuration backups. Another serves the desired state of a fleet next to the state the machines actually have. The documents are large because the things they describe are large. Nothing about the export is exotic. A handler builds a Rust value, calls `json::to_string`, and hands the `String` to the HTTP stack.

The cost shows up when two or three of those exports overlap. The value is already in memory. The string is a second copy, and it has to exist in full before the first byte is written to the socket. A 1 GiB document means about 1.00 GiB of extra heap for that one response. Ten concurrent downloads of it mean about 10 GiB, even when all ten are the same catalog. The process does not slowly accumulate that. It jumps, one allocation growth at a time, and the OOM killer is uninterested in the fact that the extra memory was only the encoding.

We wanted the encoding to stay small while the socket caught up. This article is about `midiserde::stream`, the module that does that, and about the choices that kept it small. The chapter [Streaming JSON over HTTP](./stream.md) is the guide. This is the reasoning.

## Where it comes up

The shape is the same in a few places we keep meeting.

A configuration dump or backup is a snapshot of objects the service already holds. A database export is a long sequence of rows. Desired state and actual state are two large documents that operators diff. A list endpoint that was fine at a thousand items is a different program at a million, if it still materializes the JSON before sending it.

In all of those, the expensive object is often already built, or it can be produced one element at a time. The part that blows up is the serialized copy.

## What it looks like

The body is an ordinary `http_body::Body`. A server puts it in an axum response. A client wraps it in a reqwest body. Hyper will take it too. The value needs `Serialize + Send + 'static`. The iterators that `Serialize` builds do not need to be `Send`, because serialization does not run on the task that polls the body.

Serving a shared catalog is the handler below. One `BodySerializer` lives in application state. Each request clones it, which shares the settings and the worker threads, and passes `Shared(Arc::clone(&catalog))` so the ten downloads hold the catalog once. `/products` is chunked. `/products/sized` carries a `Content-Length` for the peer that insists on one.

```rust,ignore
{{#include ../../midiserde_examples/examples/stream_axum.rs:handler}}
```

Uploading is the same constructor, pointed the other way. The application sets the timeout. The library sets none.

```rust,ignore
{{#include ../../midiserde_examples/examples/stream_reqwest.rs:upload}}
```

The memory claim is measured, not assumed. `midiserde_examples/examples/stream_memory.rs` compares `json::to_string` with a drained `to_body` for two values: a `Vec` that already exists, passed through `Shared`, and a type whose `Serialize` builds one record when asked and keeps only that record. The machine is an Apple M5 (Mac17,2), 10 cores, 32 GiB RAM. The default command, `cargo run -p midiserde_examples --release --example stream_memory`, was run three times at about 100 MiB of JSON (104,856,701 bytes) and printed the same four rows each time.

| Value | Way | Peak over the starting live heap |
|---|---|---|
| In memory | `json::to_string` | 134,479,984 bytes (128.25 MiB) |
| In memory | drained `to_body` | 216,848 bytes (211.8 KiB) |
| Generated | `json::to_string` | 134,481,024 bytes (128.25 MiB) |
| Generated | drained `to_body` | 42,208 bytes (41.2 KiB) |

Once, with `STREAM_MEMORY_MIB=1024`, the JSON was 1,073,740,825 bytes. Building the string added 1,075,839,088 bytes (1026.00 MiB) for the in-memory value and 1,075,840,128 bytes (1026.00 MiB) for the generated one. That is about 1.00 GiB. Streaming added 216,848 bytes (211.8 KiB) and 42,208 bytes (41.2 KiB) for those two. The 212 KiB row is the first body in the process, so it includes starting the worker pool. The 41 KiB row is a later body. Both are the serialized side. The in-memory `Vec` was allocated before the measurement and is not part of the peak.

The string sits above the JSON size because a `String` grows by doubling and keeps that capacity. At about 100 MiB the capacity is 128 MiB. At about 1 GiB the document fills the next doubling, so the peak is about 1.00 GiB. The stream side does not grow a second copy. The run does not include socket buffers or the extra walk a `Content-Length` body does.

## Settings, briefly

Three knobs, all on `BodySerializer`. The defaults are 2 chunks of 32 KiB, and the process-wide worker pool.

`buffer_size` is how much one poll fills. 16 KiB to 256 KiB keeps that poll short. Larger chunks mean fewer polls. `buffer_count` is how many of those chunks one body may have alive. Two is enough when the transport drops each frame after writing it. More is how a stalled peer is allowed to hold more. `worker_count` gives one serializer its own threads. Use that when a value is slow to serialize or drop, including a `Serialize` that does blocking reads, so it does not stall every other body on the shared pool.

Keep one serializer in application state and clone it. The clone is the cheap object. The [chapter](./stream.md) has the longer version of this.

## What we tried, and what stayed

The body is pull-driven. The transport asks for a frame. The body sends an empty chunk to a producer and waits. The producer fills that chunk and sends it back. When the transport drops the frame, the slot is free. A slow peer slows the producer. It does not grow a buffer of JSON that nobody has read.

The first version did the serializing inside `poll_frame`, on whatever thread the transport used for that poll. A hyper connection can poll the same body from more than one thread over its life, so the serializer's state had to be `Send`. That is a hard requirement to push through miniserde. `Serialize` hands back a `Box<dyn Seq>` or `Box<dyn Map>` whose iterators are tied to the value, and a derived struct's iterator is not, in general, `Send`. Proving it anyway meant a second set of traits, eager copies of `with` adapters so the copies would be `Send` even when the original was not, and a body that pointed at its own stack, which is where the `unsafe` was. All of that existed to satisfy the poller. None of it made the JSON smaller or the memory bound tighter.

Pinning the producer to one worker thread removed the proofs and the `unsafe`. The value is moved to that thread once. Its iterators and its `Drop` run there and nowhere else. The transport thread only ever sees chunks of bytes. The notes on the polling version and the pinned one are in `designs/stream_serializer.md`. The caller's thread-locals and tracing span stay on the caller's thread. That is the visible cost of the move, and it is a better cost than a `Send` bound on every iterator in the program.

Buffers were shared at first. One pool of chunks served every upload. A single stalled upload, a peer that stopped reading and left the socket open, held chunks that another upload needed, and the second upload waited on the first's peer. Giving each body its own chunks means a stuck body only sticks itself. `designs/per_upload_buffers.md` is that correction. The limit is `buffer_count × buffer_size` per body, 64 KiB by default, and there is deliberately no process-wide cap. How many transfers exist at once is the application's decision. A library cap would be a second, hidden one.

Two further cuts were about staying small. The free slots are a semaphore, not a hand-written pool with its own free list. And the type we return is a plain `http_body::Body`, not a reqwest helper that sets headers and renames the body. The caller sets `Content-Type` and wraps the body in one line. Reqwest is no longer a dependency of the feature. `designs/minimize_reqwest.md` is that cut. The feature is named `stream`.

## What you give up

Each chunk crosses a thread. The transport's thread and the worker are not the same, and the channel between them is part of the design, not an accident. Each chunk is a fresh allocation. The semaphore bounds how many of those allocations are alive at once. It does not recycle them.

There is no total memory limit across bodies. Ten well-behaved transfers hold ten small buffers. Ten stalled connections can hold ten values, if the last chunk of each has not been produced, because `send()` returns when the headers arrive and the connection continues on its own. A server has the matching case: a client that stops reading. Timeouts and a cap on concurrency are still the application's job. The 64 KiB figure does not do that job.

A sized body walks the value twice, so anything with a side effect in `Serialize`, or a value that changes length between the passes, will show it. The second pass ending at a different length is `StreamError::LengthMismatch`. A chunked body that fails sends no final chunk. A sized body that fails is shorter than its `Content-Length`. The peer sees a broken transfer either way.

The module does not build on `wasm32`. The workers are operating-system threads. A crate that also targets `wasm32` enables the feature only for other targets.

## What we are not building next

Reading a large JSON body without buffering it, streaming deserialization, is the piece this does not do. The upload example's receiver still reads the whole body, on purpose, so the example can count records. If you need the other direction, open an issue on [Codeberg](https://codeberg.org/noclue/midiserde/issues). That is the request we would take. Nothing else is queued behind this.
