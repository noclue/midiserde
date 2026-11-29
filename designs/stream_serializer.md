# Specification: Streaming JSON `reqwest::Body` with Thread-Pinned Serialization

> **Note:** `designs/per_upload_buffers.md` replaces the parts of this document listed in its §9, including the shared buffer pool and `wasm32` support. Where the two disagree, that document wins.

## 0. How to Read This Document

This is a **refactor** of working code. Commit `a15a670` ("Add pull-driven JSON streaming for reqwest") serializes inside `poll_frame`. Its serializer state therefore moves between threads, which forced a `Send` proof system (`SendSerialize`, `SendFlatten`, `#[mini(stream)]`, `AssertSend`, eager copying of `with` adapters) and a self-referential body built with `unsafe`.

This revision **pins each serialization to one thread**. The `!Send` serializer state never moves, so the whole proof system is deleted.

"Base" below means commit `4eba148` ("Release v0.1.2"), the state before the feature. The old implementation is always called "commit `a15a670`". "M0" to "M5" are the milestones in §10.

---

## 1. Goals and Non-Goals

### Goals

1. **Simple bound.** Any `T: miniserde::Serialize + Send + 'static` can be streamed, including hand-written and third-party impls. No marker trait, attribute, wrapper or `unsafe` from users. `Sync` is not required.
2. **Many serializations per thread.** A fixed set of worker threads runs all serializations as cooperative tasks. A slow consumer costs a parked task, not a parked thread.
3. **One reason for `unsafe`.** In the `reqwest` module, the only `unsafe` is `extend_lifetime!` on the explicit stack in `ser.rs`, as in miniserde. The compiler enforces this (§3).
4. **Bounded output buffering**, as in commit `a15a670`: at most `buffer_count × buffer_size` bytes of output buffer per pool (default 2 × 32 KiB), no buffer reallocation, plus small `Bytes::from_owner` wrappers.
5. **Unchanged wire behavior.** Output is byte-identical to `miniserde::json::to_string`. HTTP framing, header handling and sized-length verification stay as they are.
6. **`derive` and non-streaming users are unaffected.** `derive/` returns to base. `with` adapters are called directly again.

### Non-Goals

- Prefetching or filling more than one chunk ahead per body.
- Moving a running serialization to a less busy worker.
- Preempting a `Serialize` impl that blocks or runs for a long time.
- Bounding traversal memory. It remains one `Box<dyn Seq>` / `Box<dyn Map>` per active nesting level, plus whatever `Cow::Owned` strings the impls create (`with::base64` allocates about 1.33× that field).

---

## 2. What Changes From Commit `a15a670`

| Area | Action |
|---|---|
| `reqwest/ser.rs` | **Keep unchanged**, apart from the lint attribute in §3 and comments. The resumable `SerializerState` / `Spill` / `Sink` core already does what the worker needs, and `serialized_len` and the wasm fallback share it. |
| `reqwest/pool.rs` | **Keep behavior unchanged.** Only two edits: add the `buffer_size()` accessor (§7.2), and rewrite the test waker with `std::task::Wake`, removing its `unsafe`. |
| `reqwest/worker.rs` | **New** (native only): the producer task and worker pool. |
| `reqwest/body.rs` | **Rewrite.** `JsonBody` becomes non-generic and exchanges buffers with its producer. Delete `ValueBox`, `BodyInner`, `SyncWrapper`, the `'static` borrow, `OnUnwind` and `unsafe impl Send`. |
| `reqwest/mod.rs` | Change bounds, add worker configuration, change `StreamError`, update docs. Remove the `SendSerialize` / `AssertSend` re-exports in M2, keeping `Shared`. The crate-root definitions go in M3. |
| `lib.rs` | Restore from base, then re-add the `reqwest` module declaration, its feature doc line, `Shared` (§6.5), and `#[cfg(test)] extern crate self as midiserde;` (§9.4; first added in M2, re-added in M3). |
| `derive/` | Restore from base, including `derive/Cargo.toml`. Restore `midiserde`'s `midi-internal` dependency line to match, unless `0.2.0` has been published. |
| `tests/stream/`, `compiletest.rs` | Delete the marker tests and restore `compiletest.rs` from base, then add the tests in §9.3. |
| `midiserde/Cargo.toml` | Remove `sync_wrapper` (M2) and `rust-version` with its comment (M1; added only for `#[diagnostic::on_unimplemented]`, base had none). Add `tokio` and `tokio-util` (M1). |

**Deleted completely:** `SendSerialize`, `SendFlatten`, all their impls, `AssertSend`, `#[mini(stream)]`, `stream_requested`, `erase_self`, `__MidiSendOk`, derive-emitted marker impls, `midiserde::__private` (`sanitize_fragment`, `OwnedValue`, `BorrowedSeq/Map`, `OwnedSeq/Map`), and the `SerializeMapBuilder` impls for `&T` and `Box<T>`.

**Not touched:** `SerializeMapBuilder` and its `HashMap` / `BTreeMap` impls exist at base and support `#[mini(flatten)]`.

---

## 3. Safety Model

### 3.1 The rule

Add to `reqwest/mod.rs`:

```rust
#![deny(unsafe_code)]
```

Put `#[allow(unsafe_code)]` on `SerializerCore::step_stack` in `ser.rs`, and nowhere else. This covers library code and the unit tests inside `src/reqwest/`.

**The lint does not see `unsafe` generated by a derive macro.** `#[derive(Deserialize)]` emits `unsafe` blocks, and they compile under `deny(unsafe_code)` without an error (checked with base `derive/`; a hand-written block in the same module was rejected). So do not derive `Deserialize` anywhere under `src/reqwest/`, including its tests. The lint cannot enforce this rule. `#[derive(Serialize)]` at base emits no `unsafe`.

Out of scope: the deserialization `unsafe` that exists at base (`with/wire.rs`, code emitted by `derive/src/de.rs`), and the `GlobalAlloc` impl in the slow-consumer integration test. For this reason the lint is not crate-wide.

### 3.2 Why no `Send` proof is needed

- `T` moves to a worker **once**, inside the closure given to `spawn_pinned`. That closure must be `Send`, so the compiler requires `T: Send`.
- The future is created **on the worker** and never leaves it. It does not need to be `Send`, so it can hold `Fragment`, `Box<dyn Seq>`, `Rc`, or anything else the user's impl returns.
- What crosses threads: `T` (moved once), then `ChunkLease`, `bool`, channel handles and task wakers. All are `Send`, checked by the compiler.
- `T` lives in the producer's future and is borrowed by an ordinary local:

  ```rust
  let mut state = SerializerState::new(&value); // real lifetime, no transmute
  ```

  The compiler builds the self-referential future and checks that `state` cannot outlive `value`. There is no hand-written drop-order requirement.

### 3.3 The remaining `unsafe`

`step_stack` calls `seq.next()` / `map.next()` on the top `Layer` and extends the result's lifetime so that it can push child layers onto the same `Vec`. The existing invariant stands:

- A layer is not advanced or dropped while any value borrowed from it, including child layers, is alive.
- Layers drop in LIFO order, including during unwinding (`LifoDrop` in `Drop for SerializerCore`).

A child may borrow from **inside** its parent's boxed iterator, and the `Vec` holding those boxes may reallocate. §9.1 requires a Miri test for exactly this case. A prototype of this design (current `ser.rs` and `pool.rs` copied unchanged; a producer using Tokio `mpsc` `recv`, `try_send` and `yield_now`, hand-polled outside a runtime; 40 nested self-borrowing `!Send` iterators; completion and mid-stream cancellation) passed Miri under both Stacked Borrows and Tree Borrows. That is evidence for those paths on Tokio 1.54.1 and tokio-util 0.7.20, not a proof; keep the test in the repository. M1 repeats this on the real code before `body.rs` changes.

---

## 4. Architecture

```mermaid
sequenceDiagram
    participant H as hyper (any thread)
    participant B as JsonBody (Send + Sync)
    participant P as BufferPool
    participant W as producer task (one pinned worker)

    H->>B: poll_frame(cx)
    B->>P: acquire(body_id, cx.waker())
    P-->>B: ChunkLease (or None, return Pending)
    B->>W: jobs.try_send(lease)
    B->>B: replies.poll_recv(cx)
    B-->>H: Pending
    W->>W: state.fill_chunk(&mut lease.buf, size)
    W->>B: replies.try_send(Filled { lease, last })
    H->>B: poll_frame(cx)
    B->>B: verify length
    B-->>H: Frame::data(Bytes::from_owner(lease))
    H->>P: drops Bytes, lease returns, waiters wake
```

### 4.1 Demand-driven exchange

The body acquires an empty buffer and sends it to the producer. The producer fills it and sends it back. The producer never **waits** on the pool and never registers a waker there.

It does return buffers: when a lease is dropped on the worker (a queued job whose body is gone, a failed reply, or a panic), `ChunkLease::drop` runs there, locks the pool and wakes waiters. This is safe because the wake happens after the mutex is released. Leave it on the worker; do not route dropped leases back through the body.

This gives these properties:

- **Pool behavior is unchanged.** Buffer waiting still uses the body's `Waker`.
- **The producer waits for only one external event:** the next buffer.
- **A yield after every chunk.** The producer calls `yield_now().await` after each non-final chunk. Waiting on `recv` alone is not enough: the body, on another thread, can queue the next job first, and a ready `await` does not yield. Tokio's cooperative budget would force a yield only after many chunks. On a worker, `yield_now` defers the wakeup until the scheduler has run other ready tasks, so ready producers take turns on Tokio 1.54.1. That order is scheduler behavior, **not a Tokio guarantee** (`yield_now` lists it under "Non-guarantees"). Correctness must not depend on it, and no test may assert it.
- **No prefetch.** A buffer is taken only on behalf of a body being polled.
- **Simple cancellation.** Dropping the body closes both channels. A producer waiting for a job wakes and exits; one that is filling or yielding notices at its next channel operation. No `abort`, `select!` or cancellation token.

The cost is one cross-thread round trip per chunk. §10 requires measuring it.

### 4.2 Invariants

| # | Invariant |
|---|---|
| I1 | At most one lease per body is in the exchange (`in_flight`). Both channels have capacity 1, and no send ever finds one full. |
| I2 | Only a `Filled` with `last == true` means success. A closed channel before that is an error, never end of stream. |
| I3 | The final data frame is marked `last`. No empty trailing frame is needed. |
| I4 | Every unfinished body's frame is non-empty, and every non-final frame is exactly `buffer_size` bytes. |
| I5 | The producer captures no `LocalPoolHandle`. It has no use for one: its lifetime is decided by the two channels, and the body's handle covers I6. |
| I6 | Every spawned `JsonBody` holds a `LocalPoolHandle`. This is defensive (§5.3). |

---

## 5. Dependencies, Platform Gates and Workers

### 5.1 `midiserde/Cargo.toml`

Native-only dependencies stay under the existing gate, which matches reqwest's `if_hyper!`:

```toml
[target.'cfg(not(all(target_arch = "wasm32", any(target_os = "unknown", target_os = "none"))))'.dependencies]
bytes = { version = "1.10.1", optional = true }
http-body = { version = "1", optional = true }
tokio = { version = "1.51", default-features = false, features = ["rt", "sync"], optional = true }
tokio-util = { version = "0.7.20", default-features = false, features = ["rt"], optional = true }
```

Add `dep:tokio` and `dep:tokio-util` to the `reqwest` feature and remove `dep:sync_wrapper`. `tokio-util` 0.7.20 requires Tokio 1.51 or later and Rust 1.85; its `rt` feature also brings in `futures-util`. `reqwest` stays `default-features = false`. Existing dev-dependencies stay, and the `tokio` dev-dependency gains `rt-multi-thread` for the M0 harness.

`Cargo.lock` is listed in `.gitignore` and is not tracked. Leave it that way. Keep the local file between M0 and M5, apart from adding the new dependencies, so that both measurements use the same versions. Do not run a blanket `cargo update`.

### 5.2 Layout (`midiserde/src/reqwest/`)

- `mod.rs`: public API.
- `ser.rs`: serializer core (all targets).
- `pool.rs`, `body.rs`, `worker.rs`: native only.
- `tests.rs`: hand-polled unit tests.
- `fuzz.rs`: tiny-buffer fuzz tests (`cfg(test)`, §9.4).

Put the new native-only items behind the existing platform predicate. Consolidating the repeated `cfg` blocks is welcome but not required.

### 5.3 Facts about `LocalPoolHandle` (tokio-util 0.7.20)

Verified against its source:

1. `spawn_pinned` spawns onto the **worker's** runtime, so `to_body` stays a synchronous function that works **outside** a Tokio runtime.
2. Each worker is a thread running a `LocalRuntime`. A task never leaves it.
3. `spawn_pinned` picks the worker with the fewest tasks. Parked producers count, so this balances task count, not CPU load.
4. **Dropping the last handle does not cancel unfinished tasks.** Each task's wrapper keeps a clone of its worker's job sender until the task finishes, so the worker loop cannot exit before then. A prototype confirmed it: a parked task completed after the last handle was dropped. This comes from the implementation, not a documented promise. So `JsonBody` still owns a handle (I6), which keeps correctness independent of it at negligible cost.
5. `LocalPoolHandle::new` blocks briefly while threads start, and **panics** if a thread or runtime cannot be created.
6. A panic in a task does not kill its worker.
7. Dropping the `JoinHandle` detaches the task, which is what we want.
8. Each `spawn_pinned` creates **two** tasks: a `Send` wrapper on the worker's runtime, which passes a closure over an unbounded channel, and the local task itself. It also creates a oneshot channel and an abort handle. This adds some latency before a producer first runs.
9. Worker threads are **unnamed**, and `LocalPoolHandle` offers no way to name them. Panic messages say `thread '<unnamed>'`.

### 5.4 Worker pool ownership

- The default worker count is `std::thread::available_parallelism()` capped at `MAX_DEFAULT_WORKER_COUNT = 4`, or 1 if parallelism cannot be read.
- A **process-wide shared pool** of that size lives in a `OnceLock`. It is created by whichever comes first: a one-shot constructor (`to_body`, `to_sized_body`, `json_stream`, `json_stream_sized`), or `BodySerializer::new()` / `build()` **without** `worker_count`. `build()` creates it immediately, even if no body is ever made, because the struct holds a handle. Once created, it lives until the process exits.
- `BodySerializerBuilder::worker_count(n)` creates a **dedicated** pool in `build()`, shared by clones of that `BodySerializer`. Its threads exit after every handle is dropped and every task has finished.
- Worker threads are never joined.

Worker count limits how many chunks can be filled **at once**, not how many bodies can be in progress.

**Why this default:** commit `a15a670` serializes on the caller's runtime threads and can use every core. Pinning moves that work to separate threads, so a fixed small count would cap throughput across the whole process. The cap of 4 limits the extra threads a library creates. It is a judgment call. In one synthetic 10-core prototype (no hyper, TLS or network), raising 4 workers to 10 changed throughput by at most about 4% with 16 equal bodies, while both were well below direct serialization (§10). That harness used blocking consumer threads, which compete with workers for CPU, so it could hide a benefit from more workers. The figure has not been independently reproduced. M5 measures this again. An uncapped default would also start one thread per core on first use, even in a single-threaded application.

---

## 6. Public API

### 6.1 Bound

Every streaming entry point uses:

```rust
T: miniserde::Serialize + Send + 'static
```

This applies to `to_body`, `to_sized_body`, the four `BodySerializer` constructors and the four `RequestBuilderExt` methods. `serialized_len` keeps its current signature. wasm uses the same bound so code is portable. **This is a deliberate cost:** wasm serializes on the calling thread and does not need `Send`, but a wasm caller holding an `Rc` still cannot use `to_body`.

### 6.2 `BodySerializer`

```rust
pub const DEFAULT_BUFFER_COUNT: usize = 2;
pub const DEFAULT_BUFFER_SIZE: usize = 32 * 1024;
pub const MAX_DEFAULT_WORKER_COUNT: usize = 4;

#[derive(Clone)]
pub struct BodySerializer {
    pool: Arc<BufferPool>,
    workers: LocalPoolHandle,
}

impl BodySerializerBuilder {
    /// Dedicated worker threads. Unset: the process-wide shared pool (§5.4).
    /// `build()` panics on 0, or if a thread cannot be created.
    pub fn worker_count(self, count: usize) -> Self;
}
```

`BodySerializerBuilder` stays `Copy` (`worker_count: Option<usize>`). All other methods keep their names. `new()` still eagerly allocates the buffers. The one-shot `to_body` still uses a new lazy buffer pool per body, with shared workers. `__pending_count` and `__alloc_count` stay.

On wasm, `worker_count` is recorded in the builder and otherwise ignored; the wasm `BodySerializer` needs no field for it. As with the buffer settings, `build()` panics on a zero count on every target, so code behaves the same everywhere. Do not add `allow(dead_code)` for this in advance; add it only if the wasm Clippy gate warns.

Add a compile-time assertion, on every target, that `BodySerializer` is `Send + Sync + Clone`. Applications commonly keep one in shared state.

### 6.3 `JsonBody`

`JsonBody` is **no longer generic**. `to_http_body<T>` and `to_sized_http_body<T>` return `JsonBody`.

- `Send`, `Sync` and `Unpin` follow from its fields. Do not write `unsafe impl Send` or `Sync`. Add a compile-time assertion for all three.
- `Debug` is **not** derivable, because `BufferPool` does not implement it. Keep a hand-written impl that prints `body_id`, `expected_total`, `emitted_bytes`, `in_flight` and `done`, and ends with `finish_non_exhaustive()`.

### 6.4 `StreamError`

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum StreamError {
    /// A sized body did not match its `serialized_len` pre-pass.
    LengthMismatch { expected: u64, actual: u64 },
    /// The producer ended before finishing: a `Serialize` impl panicked,
    /// or its worker stopped.
    SerializerStopped,
}
```

`SerializerStopped` deliberately carries **no cause**. Callers cannot tell a panic from any other stop, and the panic message goes only to the panic hook. Say so in its rustdoc.

`StreamError` implements `std::error::Error`, with these `Display` messages:

- `LengthMismatch`: `JSON stream length mismatch: expected {expected} bytes, streamed {actual}` (unchanged).
- `SerializerStopped`: `JSON serializer stopped before the body was complete`.

The wasm fallback constructs neither variant. This needs no `allow(dead_code)`: the compiler does not report unconstructed variants of a public, exported enum (checked with a wasm Clippy probe). The wasm-only `allow` that commit `a15a670` has on `length_mismatch` goes away with that constructor.

The `expected()` / `actual()` accessors are removed. The feature is unreleased, so this breaks no published API.

### 6.5 `Shared<P>`

**Keep `Shared`** at the crate root as a safe convenience: miniserde does not implement `Serialize` for `Arc<T>`. It forwards `Serialize` and `SerializeMapBuilder` (for flatten) through `Deref`, and keeps its current derives and `Deref` impl. It has no marker impl and no bound beyond `P::Target`. `Shared<Arc<T>>` can be streamed when `T: Send + Sync`, which the compiler checks through `Arc`. It no longer exists for safety reasons, so `reqwest` re-exports it only as a convenience.

### 6.6 `RequestBuilderExt` and framing (behavior unchanged)

Keep `attach_json` as implemented:

1. Reset the body to `Body::default()`.
2. If `try_clone()` is `None`, the builder holds an error: drop `value`, spawn nothing, skip `serialized_len`, and return the builder.
3. Otherwise build the body, remove `Content-Length` and `Transfer-Encoding`, keep `Content-Type` only if **every** existing value is one JSON media type (else set `application/json`), and reassemble with `from_parts`. A JSON media type is `application/json`, or a single `type/subtype` whose subtype ends in `+json` and has a name before that suffix. Parameters after `;` are ignored. A comma-separated list (`text/plain, application/x+json`) and a bare `+json` are not JSON media types.

Unsized bodies use chunked encoding on HTTP/1.1. Sized bodies set `Content-Length` from a pre-pass that runs **on the calling thread** before `value` moves to a worker. Streaming bodies cannot be cloned, so redirects and retries cannot replay them.

---

## 7. Component Specifications

### 7.1 `ser.rs` (unchanged)

The code is the reference. The contract `worker.rs` depends on:

- `SerializerState::new(&'a dyn Serialize)`.
- `fill_chunk(&mut Vec<u8>, limit)` appends up to `limit` bytes without reallocating. It resumes mid-string, mid-escape or mid-number through `Spill`.
- `is_finished()` is true on the call that writes the final byte, including at `limit == 1`.

Preserve the escape table, lowercase hex digits, windowed linear string scan, `LifoDrop`, and `ChunkSink` / `CountingSink` / `StringSink`.

Rewriting this core as an `async` writer is **out of scope**. It would replace tested code and split it from the synchronous `serialized_len` and wasm paths.

### 7.2 `pool.rs` (behavior unchanged)

Keep: eager and lazy pools, `acquire` returning a `ChunkLease` or registering a waker, panic-safe `ChunkLease::drop` that returns the buffer and wakes all waiters outside the lock (with `WakeRest`), poison-tolerant locking, `deregister`, and the counters. Waking all waiters remains necessary: a woken body may be cancelled before it polls again.

*Known issue, predates this refactor, out of scope:* `acquire` and `deregister` can drop an old `Waker` while holding the pool mutex (`clone_from`, `retain`). That runs waker-defined code under the lock, and worker-side lease drops now use the same mutex. Track it separately; do not change it here. It needs an unusual custom waker and has not been reproduced.

*Fairness, not implemented.* `ChunkLease::drop` returns one buffer and then wakes **every** waiter. Whoever polls first takes that buffer. On a single-threaded runtime the upload that just released it polls again first, so a waiting upload sends nothing until the holders finish. Confirmed with release-build HTTP uploads of about 200 MB to a local server, one run per setup: 1 buffer and 2 uploads (single- and multi-threaded) left the second idle until the first finished; 2 buffers and 3 uploads on a single-threaded runtime left the third idle until the others finished; the same 2/3 case on a multi-threaded runtime started all three within 35 ms, and 2 buffers with 6 uploads started all six within 83 ms. So a shared serializer with the default 2 buffers can hold an upload until its request times out, depending on scheduling.

Document one buffer per concurrent upload. Do **not** change wake order yet. A follow-up may hand each freed buffer to the longest-waiting upload (wake only the oldest waiter) instead of waking everyone. That replaces the "wake all waiters" rule in this section, so this paragraph has to be accepted before the pool changes.

Add one accessor:

```rust
impl ChunkLease {
    /// The configured chunk limit. Not the `Vec` capacity.
    pub(crate) fn buffer_size(&self) -> usize {
        self.pool.buffer_size
    }
}
```

Do **not** return `initial_cap` or `buf.capacity()`. Capacity may exceed the configured size, and using it as the `fill_chunk` limit would break I4.

### 7.3 `worker.rs` (new)

```rust
pub(crate) struct Filled {
    pub(crate) lease: ChunkLease,
    pub(crate) last: bool,
}

/// Runs on one thread for its whole life. Its future is intentionally !Send.
pub(crate) async fn produce<T: Serialize>(
    value: T,
    mut jobs: mpsc::Receiver<ChunkLease>,
    replies: mpsc::Sender<Filled>,
) {
    let mut state = SerializerState::new(&value);
    while let Some(mut lease) = jobs.recv().await {
        // A job can still be queued after the body was dropped.
        if replies.is_closed() {
            break;
        }
        let limit = lease.buffer_size();
        state.fill_chunk(&mut lease.buf, limit);
        let last = state.is_finished();
        match replies.try_send(Filled { lease, last }) {
            Ok(()) => {}
            // The body is gone. The lease in the error returns to the pool.
            Err(TrySendError::Closed(_)) => break,
            // At most one lease is in the exchange (I1).
            Err(TrySendError::Full(_)) => unreachable!("reply channel full"),
        }
        if last {
            break;
        }
        // Let other producers on this worker run.
        tokio::task::yield_now().await;
    }
}
```

Spawning:

```rust
let (jobs_tx, jobs_rx) = mpsc::channel(1);
let (replies_tx, replies_rx) = mpsc::channel(1);
drop(workers.spawn_pinned(move || produce(value, jobs_rx, replies_tx)));
```

Use `try_send` for replies, not `send(..).await`. Even with free capacity, `send` can return `Pending` because of Tokio's cooperative budget, while still holding the lease. `Full` is a broken invariant. It panics, and the body then reports `SerializerStopped`.

Requirements:

- **Spawn when the body is constructed.** The producer takes no buffer until a job arrives, so a body that is never polled holds none. Storing `T` in the body until first poll would reintroduce a `Sync` requirement.
- **Keep exactly two await points:** `jobs.recv()` and `yield_now()`. In particular, never wait on the buffer pool from the producer.
- **Do not use `catch_unwind`.** A panic unwinds the task. The current `lease` returns to the pool through its `Drop`, the stack unwinds through `LifoDrop`, and the closed channel becomes `SerializerStopped`. The panic hook still prints the message. With `panic = "abort"`, the process aborts as usual.

### 7.4 `body.rs` (rewrite)

```rust
pub struct JsonBody {
    jobs: mpsc::Sender<ChunkLease>,
    replies: mpsc::Receiver<Filled>,
    pool: Arc<BufferPool>,
    /// Defensive (I6, §5.3). `None` only in hand-polled unit tests.
    _workers: Option<LocalPoolHandle>,
    body_id: u64,
    expected_total: Option<u64>,
    emitted_bytes: u64,
    in_flight: bool,
    done: bool,
}
```

`poll_frame`:

1. If `done`, return `Ready(None)`. This comes **before** any pool access.
2. If not `in_flight`:
   - `pool.acquire(body_id, cx.waker())`; on `None`, return `Pending`.
   - `jobs.try_send(lease)`. In both error cases the lease inside the error drops back to the pool.
     - `Closed`: set `done` and return `Err(SerializerStopped)`.
     - `Full`: a broken invariant (I1). `debug_assert!(false, "job channel full")`; in release builds, still set `done` and return `Err(SerializerStopped)`.
   - Set `in_flight`.
3. `replies.poll_recv(cx)`, in the **same call** that sent the job, so the waker is registered:
   - `Pending`: return `Pending`.
   - `Ready(None)`: set `done`, return `Err(SerializerStopped)`.
   - `Ready(Some(filled))`: continue.
4. Clear `in_flight`, set `done = filled.last`, add the length to `emitted_bytes`, and `debug_assert!` the buffer is non-empty.
5. For sized bodies, if `emitted > expected || (emitted == expected) != done`, set `done` and return `Err(LengthMismatch)`.
6. Return `Ready(Some(Ok(Frame::data(Bytes::from_owner(filled.lease)))))`.

**Why step 5 has this exact form:** once an `Ok` frame brings the total to `expected`, hyper's length encoder is at EOF and drops the body without polling again. Without the `==` clause, a longer second pass could be delivered as truncated JSON under a valid `Content-Length`.

`is_end_stream` returns `done`. `size_hint` is exact zero when done, exact `expected - emitted_bytes` when sized, and the default otherwise. `emitted_bytes` never exceeds `expected` while `done` is false.

`Drop` calls `pool.deregister(body_id)`. Field drops close both channels.

**Test constructor:** `#[cfg(test)]` `JsonBody::detached(value, pool, expected)` returns the body (`_workers: None`) and the boxed, pinned `produce` future without spawning it. Tests then poll both on one thread. Its bound is `T: Serialize + 'static`, with no `Send`; the boxed future needs `'static`.

---

## 8. Lifecycle, Failures and Behavior Changes

### 8.1 Outcomes

| Event | Result |
|---|---|
| Final chunk | `Ok` frame, body done. The producer then drops `state` and `value`. |
| `Serialize` panics | Lease returns to the pool, then `SerializerStopped`. Later polls return `None`. Worker survives. |
| Producer or its runtime disappears for another reason | `SerializerStopped`. Not expected in normal operation: workers outlive their unfinished tasks. |
| Sized mismatch | `LengthMismatch`. Dropping the body ends the producer. |
| Body dropped while producer waits for a job | Producer wakes, exits and drops `value`. |
| Body dropped during a fill | That fill finishes (at most one chunk), the send fails, the lease returns, the producer exits. |
| Body dropped while producer is yielding | The producer resumes, finds `jobs` closed (or a queued job with `replies` closed) and exits. |
| Body dropped before first poll | Producer exits without taking a buffer. |

A chunked request that fails must **not** receive the terminating zero-length chunk.

### 8.2 Behavior changes to document in rustdoc

1. `Serialize` and `T`'s `Drop` run on a **worker thread**. The caller's thread-locals and tracing span are not there. A Tokio context **is** present, but it is the worker's own single-threaded runtime, not the caller's: `Handle::current()` and `tokio::spawn` silently use it, and `block_on` panics. Work spawned there competes with serialization, so do not rely on it.
2. `T` is dropped **on the worker, asynchronously**, possibly after the body is dropped or the response arrives. Do not expect an `Arc` count to fall immediately.
3. A panic during streaming becomes a body error and no longer propagates to the polling task. A panic during the `serialized_len` pre-pass still propagates to the caller.
4. The first `poll_frame` that obtains a buffer normally returns `Pending`.
5. The library starts background threads that are never joined. The shared pool lives until the process exits (§5.4).
6. For sized bodies, the two passes run on different threads. Thread-local-dependent output that changes length produces `LengthMismatch`. As before, a change that preserves length is not detected.
7. Creating a worker pool **blocks** the caller while threads start. This happens on the first one-shot call or the first `build()` / `new()` that needs the pool (§5.4), possibly on a runtime thread. Other threads that need the shared pool at the same time block until it is ready.
8. Creating a worker pool **panics** if a thread or runtime cannot be created. Add `# Panics` sections to `to_body`, `to_sized_body`, `RequestBuilderExt::json_stream` and `json_stream_sized`, `BodySerializer::new` (and note it for `Default`), and `BodySerializerBuilder::build` (which also panics on a zero count or size).
9. **Do not use after `fork()`.** A child process does not get the worker threads. Do not use an inherited `BodySerializer`, `JsonBody` or already-initialized shared pool there: a body may stay pending forever instead of failing. (Reasoned from `fork` semantics; not tested.)
10. At **process exit**, values still held by producers may never be dropped. Do not rely on `T`'s `Drop` for flushing or other required cleanup.

### 8.3 Limits to document

- **A blocking or slow `Serialize` impl or `Drop` stalls every producer on its worker.** `Serialize` impls must not block, call `block_on`, or wait for another streaming body to progress. While such a worker is stalled, leases already queued to its bodies, even cancelled ones, stay checked out. This can also delay bodies on other workers that share the buffer pool.
- **A body that stops being polled can pin one buffer** while its filled chunk waits in the reply channel, until it is polled again or dropped. Frames held by the consumer pin buffers too. If stalled bodies and frames hold every buffer in a shared pool, other bodies wait. Allow at least one buffer for each upload sharing a serializer. The default is 2, so a third concurrent upload can wait until another finishes (§7.2). [`http_body::Body::collect`](https://docs.rs/http-body/latest/http_body/trait.Body.html#method.collect) keeps every chunk, so collecting a body that needs more buffers than the pool has waits forever. Middleware or tests that buffer a whole request body can hang the same way. One-shot `to_body` uses its own pool.
- **Per-body memory is outside the output-buffer bound.** Every body spawns its tasks (§5.3) when constructed, even if never polled, and allocates two channels (Tokio allocates a block of slots for each, whatever the capacity), the task bookkeeping and the moved `T`. This grows with the number of live bodies. One reviewer's prototype measured about **5.2 KiB per body** across 10,000 never-polled bodies, including a `T` of three `u64`s and a lazy `BufferPool` each; creating them took 23 ms on 4 workers. It has not been reproduced here, so treat it as an order of magnitude.
- **`Drop` of `T` runs on the worker stack.** `LocalPoolHandle` starts ordinary threads and has no stack-size setting, so the stack is the platform default for a secondary thread, smaller than the main thread on some systems. A linked chain of boxed nodes that drops on an 8 MB main thread can overflow the worker and abort the process. Dropping the body without reading it is enough, because the value is dropped on the worker either way. Observed on one machine: debug crashed in a body at 20,000 levels (10,000 worked) while the main thread reached 60,000; release crashed in a body at 100,000 (60,000 worked) while the main thread reached 250,000 and crashed at 500,000. Document the limit. Do not build a custom worker pool to set the stack size unless a later spec says so.

---

## 9. Verification

### 9.1 Unit tests (must pass under Miri)

Drive `JsonBody::detached` and its producer by hand with a no-op waker: poll the body, poll the producer, poll the body. This needs no threads or runtime. Mark tests that start real workers `#[cfg_attr(miri, ignore)]`.

**Do not construct a `BodySerializer` in these tests.** `BodySerializer::new()` and `build()` start real worker threads (§5.4), even if the test never spawns on them. Create the pool directly with `BufferPool::eager(count, size)` (or `lazy`), pass it to `detached`, and read its `pending_count()` and `alloc_count()`. The `__pending_count()` and `__alloc_count()` methods exist only on `BodySerializer`. For a sized body, call `serialized_len(&value)` before moving `value` into `detached`, and pass the result as `expected`.

```sh
cargo +nightly miri test -p midiserde --features reqwest --lib reqwest::
MIRIFLAGS="-Zmiri-tree-borrows" cargo +nightly miri test -p midiserde --features reqwest --lib reqwest::
```

**`src/reqwest/tests.rs` must be ported.** Its tests build bodies through `BodySerializer`; switch them to the pattern above. `auto_traits` loses its type parameters because `JsonBody` is no longer generic. In `shared_arc_and_assert_send`, keep the `Shared` half and delete the `AssertSend` half in M2. Also in M2, delete the `unsafe impl SendSerialize` lines for `Boom` and `Flip`. They would still compile until M3, so the compiler will not point them out. The current `drive` helper treats `Pending` as a leaked buffer, which is now normal. Keep the byte assertions and change the driver to: poll the body, poll the producer, poll the body. Use `std::task::Waker::noop()` (Rust 1.85, the feature's minimum). Do not build a `RawWaker`; that needs `unsafe`. Keep driving the body and producer in that order, since nothing wakes a no-op waker.

Miri is slow: the tests in commit `a15a670` have taken from about 1.5 to 5 minutes. Keep the new cases bounded. Test **selected** cancellation offsets, not every one.

Required:

- The parity tests inside `ser.rs`, unchanged (they are synchronous).
- The producer yields after a non-final chunk. Without a `JsonBody`, create the two channels, queue a lease with `jobs.try_send`, and poll the hand-polled producer once with a counting `std::task::Wake` waker. Then assert that the poll returned `Pending`, the waker was woken, **and** `replies.try_recv()` returns a non-final chunk. **Only the producer may get the counting waker.** In particular, do not call `replies.poll_recv` or `poll_frame` with it. `Pending` alone proves nothing, since a producer without the yield also returns `Pending` while waiting for its next job; the wake is what tells them apart. If the same waker is registered on the reply channel, sending the reply wakes it and the test passes without the yield. (Checked on the prototype: with the yield removed, the test fails; with the waker also on the reply channel, it passes.) This works only outside a runtime, where `yield_now` wakes immediately; inside one, it defers the wake. It tests that the producer yields, not the order in which a worker then runs tasks (§4.1).
- **Self-borrowing nesting:** a `!Send` iterator (holding an `Rc`) that yields a reference to a field **inside its own box**, nested at least 40 deep so the layer `Vec` reallocates. Run to completion at `buffer_size` 1, 7 and 64.
- **Cancellation with a live stack:** using the same value, drop the body and then the producer, and separately the producer and then the body. At `buffer_size == 1`, choose about five offsets: after the first chunk, mid-descent, at the deepest layer, inside the escaped string, and while closing containers.
- One-byte frames, sized and unsized.
- All three length mismatches: underflow, mid-chunk overflow, and `emitted == expected && !done`. Use a type with an `AtomicBool` or `Cell` that changes length between passes.
- Drop the body while a yielded `Bytes` is alive; poll after `None` while every buffer is held.
- Woken-waiter cancellation: A holds the only buffer, B and C wait, release it, drop B unpolled, C proceeds.
- Producer dropped early gives `SerializerStopped`, and the buffer is returned.
- A queued job whose body is gone is not serialized.
- Panic: catch the unwind from the **producer** poll, drop that future, then check the body yields `SerializerStopped` and then `None`, and the buffer count is intact.
- The panicking-waker pool test, rewritten with `std::task::Wake`.
- The existing content-type test.

### 9.2 Integration tests with real workers (`tests/reqwest.rs`)

**Porting (M2; the attribute cleanup in M3):** remove marker bounds and the `unsafe impl SendSerialize` lines for `Flip` and `Bomb` in M2, and `#[mini(stream)]` by M3. Poll helpers can no longer treat `Pending` as an error. Use a small safe `block_on` (a thread-parking waker implemented with `std::task::Wake`) with a test timeout so a lost wakeup fails instead of hanging.

Three tests depend on the old model and need more than a mechanical port. Handle all three in M2:

- `with_map_order_and_rc_iterator_cross_thread` asserts that the `with` adapter starts on the polling thread, then moves the body to another thread mid-stream, and panics on `Pending`. Rewrite it. **Keep the map-order assertion** (`{"field":{"z":1,"a":2}}`, through both `json::to_string` and streaming), because `tests/stream/pass_with_order.rs` is deleted in M3. Still stream the `Rc`-iterator struct and compare bytes, with no assumption about threads. Rename the test to match. The new `!Send`-iterator test in M4 covers the rest.
- `assert_send_field_enables_streaming` tests only `AssertSend`. Delete it.
- In `output_matches_json_to_string`, the `SkipParam` case calls `require::<SkipParam<NotSendSerialize>>()` to test the marker. Delete `require` and keep the streaming assertion. Also **rename `NotSendSerialize`** (for example, to `Plain`): the old name would match the M3 name search.

**New behavior tests (M4).** Add:

- A `Send` value with a hand-written `Serialize` whose iterator is `!Send` streams correctly, including through a `with` adapter.
- A `Send + !Sync` value (containing a `Cell`) streams.
- `to_body` called outside any Tokio runtime, then consumed.
- A temporary dedicated `BodySerializer` is dropped immediately after creating the body; the body still completes. This is a behavior regression test. It would also pass without I6 today (§5.3), so it does not prove that the handle field is needed.
- **Concurrency:** `worker_count(1)`, `buffer_count = S + 1`, S bodies stalled while each holds one frame, and at least 8 other bodies that must all complete. Then release the S bodies and complete them.
- Dropping a body mid-stream, and dropping one never polled, eventually drops the value (observe with a drop flag and a timeout).
- With `worker_count(1)`: one body panics and yields `SerializerStopped`, then another body completes on the same worker and pool.
- HTTP: a panic mid-stream fails the request, and the server never sees the terminating chunk.

Keep all existing framing, header, invalid-URL, body-replacement, sized-mismatch and pool-reuse tests.

### 9.3 Compile tests

Add under a new directory, run by `compiletest.rs` only with both `macros` and `reqwest` enabled:

- **fail:** a derived struct containing an `Rc` passed to `to_body` is rejected as not `Send`. Keep the `.stderr` refreshable with `TRYBUILD=overwrite`.
- **pass:** derived self-recursive and mutually recursive structs, and a struct with a flattened map, can all be passed to `to_body` without attributes.

All base tests must pass without edits.

### 9.4 Fuzz tests

With real workers, every chunk costs a cross-thread round trip. At one-byte frames that would cut the number of cases a time budget covers by orders of magnitude (an estimate; not run). So split the fuzzing in two. Both parts keep all invariants and the FIFO / LIFO / interleaved release schedules.

**Library part: `src/reqwest/fuzz.rs`** (`#[cfg(test)]`, native only)

- Holds the `TINY_BUFFERS` cases and the deterministic deep-nesting test at `buffer_size == 1`.
- Hand-polls `JsonBody::detached` and its producer on one thread. `detached` exists only under `cfg(test)`, so **integration tests cannot use it. Do not make it public.**
- Keep the derived wrappers (flatten, rename, skip, base64) at tiny buffers. For `#[derive(midiserde::Serialize)]` to resolve inside the library, add `#[cfg(test)] extern crate self as midiserde;` to `lib.rs` **in M2**. M3 restores `lib.rs` from base, which removes the line, so M3 adds it again. With base `derive/`, this setup (flatten, rename, skip, `skip_serializing_if`, base64 and an enum, in a module under `deny(unsafe_code)`) has been compiled and run. Gate the module on the features it needs (`macros`, `base64`).
- `arbitrary` and `arbtest` are dev-dependencies and are available here. Mark every test in this module `#[cfg_attr(miri, ignore)]`; §9.1 already covers the unsafe paths under Miri, and the Miri filter `reqwest::` would otherwise include these.
- Build the `BufferPool` directly, as in §9.1. With frames held, two things can stop progress. If `pool.pending_count()` increased, the pool is empty: release a frame. Otherwise poll the producer.

**Integration part: `tests/reqwest_fuzz.rs`** (real workers)

- Keeps the `LONG_BUFFERS` cases.
- Adds a few **fixed** cases at `buffer_size` 1 and 7, so tiny chunks still cross real threads.
- Polls with `block_on`. There are two kinds of `Pending`, and they need opposite handling. Tell them apart **before parking**, by checking whether `__pending_count` increased during that poll:
  - **Increased (pool empty):** if the harness holds frames, release one and poll again. Parking would deadlock, since only that release can wake the body.
  - **Unchanged (waiting for the reply):** park on the waker and release nothing.

  This works because every failed `acquire` increments the count, including repeat waits by one body. It assumes the harness is the pool's only user.

Shared generators may be duplicated or included from one file with `#[path]`; do not add a public API for them. Remove the `unsafe impl` in both parts. `#[mini(stream)]` attributes go in M3.

### 9.5 Slow-consumer, flat-heap test (`tests/reqwest_slow_consumer.rs`)

Keep the dataset, tracking allocator, slow keep-alive server, digest check and assertions. Change:

1. Use `Shared(Arc::clone(&dataset))`.
2. Replace `BodySerializer::default()` with `BodySerializer::builder().worker_count(1).build()`. With several workers the warm-up is racy: a worker's task count falls **asynchronously** after a body finishes, so the measured body could land on a worker that was never warmed up.
3. **Warm up the worker** before the heap baseline: after the plain warm-up request, create and fully consume a small body on the **same** `BodySerializer`, without opening another connection (poll it with `block_on` on a separate thread). This keeps thread startup and one-time runtime allocations out of the baseline.
4. Before the post-request leak check, wait with a timeout until `Arc::strong_count(&dataset) == 1`, since the value drops asynchronously.

The allocator counts all threads, so the thresholds (peak below 128 KiB, leftover below 32 KiB) now include worker bookkeeping. If they fail, first check that the progress samples are flat. If they are, only the fixed allowance may be raised; record measured values in the commit message. Samples that grow indicate a bug.

---

## 10. Milestones

Each milestone must compile and pass its gate before the next starts.

**M0: Baseline.** First add `rt-multi-thread` to the `tokio` dev-dependency features; it is not currently enabled. On otherwise unmodified code, record test results and measure throughput: the time to drain bodies from `to_http_body` in a release build at 32 KiB buffers. Measure at least a string-heavy and a number-heavy payload, each as:

- one body of about 50 MiB;
- 16 concurrent bodies of **equal** size;
- 16 concurrent bodies of **mixed** sizes (for example, a few large and many small). Equal sizes can hide uneven load, since a body never changes workers. Also record per-body completion times.

Run consumers on a multi-thread Tokio runtime, with each body in its own spawned task, and record the core count. Each consumer drops a frame before polling for the next.

**Use the same buffer configuration for every measurement**, so that bodies never wait for a buffer and only serialization and handoff are timed. A `BodySerializer` ties a buffer pool to its workers. The default has only 2 buffers, which 16 bodies would contend for. A separate serializer per body would instead create up to 16 × `n` threads once `worker_count(n)` is set. So, for each run, build **one** serializer with `buffer_count(32)` (twice the largest concurrency) and `buffer_size(32 * 1024)`, create all of that run's bodies from it, and use this setup for the single-body runs too. After each run, check that `__pending_count()` is 0. If it is not, a body waited for a buffer and the result is not comparable.

Keep the harness (an example or bench in `midiserde/`) so M5 can rerun it. It must keep compiling through every later milestone:

- declare it in `Cargo.toml` with `required-features = ["reqwest"]`;
- use payloads such as `Vec<String>` and `Vec<f64>`, which satisfy both the old and the new bounds with no attributes;
- do not write out the `JsonBody` type, which loses its type parameter;
- poll with `std::future::poll_fn`, which works before and after the change.

M5 changes only `worker_count`. Its default run leaves `worker_count` unset; the others set it. Buffer settings stay as in M0.

*What to expect:* synthetic prototypes without hyper, TLS or network found pinned serialization at about **0.5× to 0.8×** the speed of direct serialization, for one and for 16 bodies. Which payload type loses most varied between prototypes, so measure both. One reviewer estimated about 10 µs of handoff per chunk. This probably matters little when the network is the bottleneck, but no prototype tested that.

**M1: Producer.** Add the Tokio dependencies and `worker.rs`, with `produce` and its hand-polled tests, including self-borrowing nesting and cancellation. The old body stays, so these tests drive `produce` directly through its two channels, with leases from a `BufferPool`; dropping the test's two channel ends stands in for dropping the body. Tests that need `JsonBody::detached` wait for M2.

Also remove `rust-version = "1.78"` and its comment now. The new tests use `Waker::noop()` (Rust 1.85), and while the field is set, Clippy's `incompatible_msrv` rejects that in tests and library code alike. Removing it enables one other lint in existing code: `manual_is_multiple_of` in `tests/reqwest_fuzz.rs`. Write that test as `*tick & 1 == 0`; do not use `is_multiple_of`, which needs a toolchain newer than 1.85. The `allow(clippy::incompatible_msrv)` attributes and their comments can then go.

*Done when:* both Miri commands, `cargo test -p midiserde --features full` and `cargo clippy --all-features --all-targets -- -D warnings` pass. Until M2 uses it, `worker.rs` needs a temporary `allow(dead_code)`; remove that in M2.
*If Miri rejects the producer path (including Tokio internals), stop and report it. Do not start M2, and do not work around it by skipping the test under Miri.*

**M2: Switch the body and port all existing tests.** Rewrite `body.rs`; add worker configuration and the new `StreamError`; change all bounds to `Serialize + Send + 'static`; remove `sync_wrapper`; add `#[cfg(test)] extern crate self as midiserde;` to `lib.rs` (§9.4). The API change breaks compilation or assumptions in **every** existing streaming test, so port all of them here:

- unit tests (§9.1);
- `tests/reqwest.rs`: non-generic `JsonBody`, `StreamError` matching in place of `expected()` / `actual()`, and the `block_on` helper (§9.2);
- fuzz tests, including the split into two parts (§9.4);
- the slow-consumer changes (§9.5).

Remove the `SendSerialize` / `AssertSend` re-exports from `reqwest/mod.rs` here (keep `Shared`).

This milestone ports existing coverage; the **new** integration behavior tests wait for M4. Marker code and test attributes such as `#[mini(stream)]` may remain, but no marker may appear in any `reqwest` signature.
*Done when:* both Miri commands, `cargo test --all-features` and `cargo clippy --all-features --all-targets -- -D warnings` pass.

**M3: Delete the proof system.** From the repository root:

```sh
git checkout 4eba148 -- derive/ midiserde/src/lib.rs midiserde/tests/compiletest.rs
git rm -r midiserde/tests/stream
```

Then re-add the `reqwest` module, feature doc line, `Shared` and the test-only `extern crate self as midiserde;` to `lib.rs`; restore the `midi-internal` dependency line; remove leftover test attributes and bounds; apply the `unsafe` lint (§3.1) and rewrite the pool test waker; add the compile tests (§9.3).
*Done when:* all tests pass, and:
- `git diff 4eba148 -- derive/` is empty.
- `grep -rnE "SendSerialize|SendFlatten|AssertSend|mini\(stream\)|sanitize_fragment|SyncWrapper|sync_wrapper" midiserde derive` finds nothing.
- `reqwest/mod.rs` has `#![deny(unsafe_code)]`, and `grep -rn "allow(unsafe_code)" midiserde/src/reqwest` finds exactly one line, in `ser.rs`. With the build passing, this makes the compiler the real check, and comments that mention `unsafe` do not matter.

**M4: Concurrency and HTTP.** Add the new behavior tests in §9.2.
*Done when:* `cargo test -p midiserde --features full --test reqwest` passes 50 runs in a row.

**M5: Finish.** Rerun the M0 measurement with `worker_count` 1, 4 and `available_parallelism()`, plus the default if it differs. Update module and crate rustdoc (§8.2, §8.3) and remove obsolete statements about `Send` and `with` collection. Add an entry under "Unreleased" in the root `CHANGELOG.md` for the `reqwest` feature, stating that it **requires Rust 1.85 or later**, as the `jiff` and `time` entries state theirs. `docs/src/changelog.md` is currently an identical copy, so update it too. Add a `reqwest` row to the feature tables in `README.md` and `docs/src/guide.md`. About the 1.85 figure: it is what `reqwest`, `tokio` and `tokio-util` declare, and no 1.85 build has been run. Some newer transitive versions declare more (in the current local lockfile, `icu_normalizer` 2.4.0, reached through `url`, declares 1.88), so a 1.85 user may need older versions of those.
*Done when:*

```sh
cargo test --all-features
ARBTEST_BUDGET_MS=2000 cargo test -p midiserde --features full --test reqwest_fuzz
ARBTEST_BUDGET_MS=2000 cargo test -p midiserde --features full --lib reqwest::fuzz
cargo test -p midiserde --features full --test reqwest_slow_consumer -- --nocapture
cargo clippy --all-features --all-targets -- -D warnings
cargo clippy -p midiserde --target wasm32-unknown-unknown --features reqwest -- -D warnings
cargo deny --all-features check licenses bans sources
```

all pass, and the before/after throughput is reported, including whether more than 4 workers helps. There is no preset throughput threshold: the maintainer decides whether the cost is acceptable, and whether the worker cap changes. Do not add prefetching or change the exchange protocol or the default to improve the numbers without a spec change.

Do not use `--all-targets` for wasm: test dependencies do not build there. `wasm32-wasip1` is unsupported because reqwest does not build for it.
