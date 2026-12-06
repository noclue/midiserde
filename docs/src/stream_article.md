# Streaming large JSON without a second copy

A service we run exports configuration backups. Another serves the desired state of a fleet next to the state the machines actually have. The documents are large because the things they describe are large. Nothing about the export is exotic. A handler builds a Rust value, calls `json::to_string`, and hands the `String` to the HTTP stack.

## The problem

The cost shows up when two or three of those exports overlap. The value is already in memory. The string is a second copy, and it has to exist in full before the first byte is written to the socket. A 1 GiB document means about 1.00 GiB of extra heap for that one response. Ten concurrent downloads of it mean about 10 GiB, even when all ten are the same catalog. The process does not slowly accumulate that. It jumps, one allocation growth at a time, and the OOM killer is uninterested in the fact that the extra memory was only the encoding.

The shape is the same in a few places we keep meeting. A configuration dump or backup is a snapshot of objects the service already holds. A database export is a long sequence of rows. Desired state and actual state are two large documents that operators diff. A list endpoint that was fine at a thousand items is a different program at a million, if it still materializes the JSON before sending it.

In all of those, the expensive object is often already built, or it can be produced one element at a time. The part that blows up is the serialized copy.

## The goal

Write the JSON to the socket in small chunks, as the socket is ready for them. Serialize a little, hand it to the network, and only serialize more when the network has drained what it was given. The encoding then stays a few tens of kilobytes however large the document is, and a slow peer slows the producer instead of growing a buffer nobody has read.

That sounds like something a serializer should already do. Neither serde nor miniserde does it out of the box, and neither can be paused midway to wait for the network.

## Why serde is the wrong shape, and miniserde the right one

In serde the control flow belongs to the owner of the data. `Serialize::serialize` is called, walks the whole value, and pushes bytes into a serializer until it returns. The sink gets no way to say "enough for now". A `Write` that blocks would block the thread, and in an async server that is the thread running everything else. Nothing in the model lets the medium tell the serializer that there is no more room.

Miniserde turns that around. `Serialize` returns a description of the value, a `Fragment`. For a sequence or a map it returns a `Box<dyn Seq>` or `Box<dyn Map>`, and the code that writes the JSON calls `next()` on it to pull the next element. The layer producing text keeps the control flow. It can stop between any two elements, keep the iterator, and come back later. That is exactly the hook a backpressure signal needs: pull when there is room, wait when there is not.

midiserde extends miniserde, so that is what we built on. `midiserde::stream` is the module that connects this pull-driven serializer to `http_body::Body`.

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

The chapter [Streaming JSON over HTTP](./stream.md) is the guide. The rest of this article is about the problems we hit joining the two halves, and what we chose.

## Challenge 1: sharing data with the HTTP layer

`http_body::Body` is pull-driven too. The transport calls `poll_frame` when it can accept more data, and the body answers with a frame or `Pending`. That matches the miniserde side well, but the borrow checker makes it awkward. The serializer borrows the value. The transport wants owned frames, handed over and written later, possibly from another task. Getting bytes across that line without the frames borrowing from the serializer, and without copying the document, took several attempts.

The only approach that worked well for us was to do the work from `poll_frame`: the transport asks, the body produces. It worked, but it pulled a lot of machinery in behind it. Each buffer is in one of two states, either handed to HTTP to be written to the peer, or waiting for the serializer to fill it. To keep track of which, we started building a system of wakers, so that a buffer coming back from the transport would wake whatever was waiting to refill it. It was correct and it was complex, and most of the complexity was ownership bookkeeping.

## Challenge 2: miniserde was not written for async runtimes

Miniserde was never meant to live next to tokio, hyper, reqwest and axum. State that is held across an `.await` has to be `Send`, so a task can move between runtime threads. Neither `Map` nor `Seq`, the miniserde iterator traits, require `Send`. A derived struct's iterator is not, in general, `Send`. An external crate like midiserde cannot add that bound to traits it does not own.

That left two options:

- **Unsafe.** Assert `Send` ourselves, with our own trait family, eager copies of `with` adapters so the copies are `Send` even when the original is not, and a body that points at its own stack. All of that existed to satisfy the poller. None of it made the JSON smaller or the memory bound tighter.
- **Pin the work to one thread.** Move the value to a worker thread once. Its iterators and its `Drop` run there and nowhere else. The transport side only ever sees chunks of bytes, and bytes are `Send`.

We took the second. It removed the proofs and the `unsafe`. It also removed the wakers from the first challenge: the worker thread blocks on a channel while it waits for a free buffer, so there is no hand-built state machine left to wake. The caller's thread-locals and tracing span stay on the caller's thread. That is the visible cost of the move, and it is a better cost than a `Send` bound on every iterator in the program. The notes on the polling version and the pinned one are in `designs/stream_serializer.md`.

## Challenge 3: buffers

With the producer on its own thread, the body is a hand-off. The transport asks for a frame. The body sends an empty chunk to the producer and waits. The producer fills it and sends it back. When the transport drops the frame, the slot is free again.

The first design shared one pool of chunks across every upload. It seemed natural, and it contended under load. A single stalled upload, a peer that stopped reading and left the socket open, held chunks that another upload needed, and the second upload waited on the first's peer. So we moved to buffers per payload. Each body has its own chunks, and a stuck body only sticks itself. `designs/per_upload_buffers.md` is that correction. The limit is `buffer_count × buffer_size` per body, 64 KiB by default, and there is deliberately no process-wide cap. How many transfers exist at once is the application's decision. A library cap would be a second, hidden one.

Once buffers belonged to one payload, the pool was no longer earning its code. A pool wants a free list, return paths, and care about who gets a buffer back. What we actually needed to know was how many buffers are alive. A semaphore tracks exactly that. A permit is taken when a chunk is created and released when the transport drops the frame, and the producer waits for a permit before serializing more. That replaced the pool.

We made one more cut in the same spirit. The type we return is a plain `http_body::Body`, not a reqwest helper that sets headers and renames the body. The caller sets `Content-Type` and wraps the body in one line. Reqwest is no longer a dependency of the feature. `designs/minimize_reqwest.md` is that cut. The feature is named `stream`.

## Does it work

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

`buffer_size` is how much the worker fills per handoff, and so the size of each frame. The poll itself only swaps chunks, so the size does not change how long it takes. Larger chunks mean fewer frames and handoffs, and more memory per body. `buffer_count` is how many of those chunks one body may have alive. Two is enough when the transport drops each frame after writing it. More is how a stalled peer is allowed to hold more. `worker_count` gives one serializer its own threads. Use that when a value is slow to serialize or drop, including a `Serialize` that does blocking reads, so it does not stall every other body on the shared pool.

Keep one serializer in application state and clone it. The clone is the cheap object. The [chapter](./stream.md) has the longer version of this.

## What you give up

Each chunk crosses a thread. The transport's thread and the worker are not the same, and the channel between them is part of the design, not an accident. Each chunk is a fresh allocation. The semaphore bounds how many of those allocations are alive at once. It does not recycle them.

There is no total memory limit across bodies. Ten well-behaved transfers hold ten small buffers. Ten stalled connections can hold ten values, if the last chunk of each has not been produced, because `send()` returns when the headers arrive and the connection continues on its own. A server has the matching case: a client that stops reading. Timeouts and a cap on concurrency are still the application's job. The 64 KiB figure does not do that job.

A sized body walks the value twice, so anything with a side effect in `Serialize`, or a value that changes length between the passes, will show it. The value is assumed not to change while it is written, and to serialize to the same bytes every time, so a different length means the caller broke that contract. We still report it as an error, not a panic: one bad value should fail one transfer, not the process. A second pass of a different length ends the body with `StreamError::LengthMismatch` before the chunk that would break `Content-Length`. A chunked body that fails sends no final chunk. A sized body that fails is shorter than its `Content-Length`. The peer sees a broken transfer either way.

The module does not build on `wasm32`. The workers are operating-system threads. A crate that also targets `wasm32` enables the feature only for other targets.

## What we are not building next

Reading a large JSON body without buffering it, streaming deserialization, is the piece this does not do. The upload example's receiver still reads the whole body, on purpose, so the example can count records. If you need the other direction, open an issue on [Codeberg](https://codeberg.org/noclue/midiserde/issues). That is the request we would take. Nothing else is queued behind this.
