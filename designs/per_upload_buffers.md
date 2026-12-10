# Specification: Dedicated Output Buffers per Streaming Body

## 0. How to Read This Document

- **Starting point:** commit `02d0bb1`, which implements `designs/stream_serializer.md` (the "base spec"). At that commit `cargo fmt --all --check` and `cargo clippy --all-features --all-targets -- -D warnings` pass, and `cargo test --all-features` passes 208 tests.
- **Precedence:** where the two documents disagree, this one wins. §9 lists what it replaces. Everything else in the base spec still applies, including thread pinning, the demand-driven exchange and the `unsafe` rule.
- This document also **drops `wasm32` support** for the `reqwest` feature (§3.5), a separate change made first.
- **Status:** an exploration. Speed and memory results are **observed and reported, not gated** (§8). Tests of correct behavior must still pass. Work on a branch. The buffer change may not be released until the maintainer accepts the results. **Dropping `wasm32` (§3.5, milestone W) is a separate decision, already made.** It stands whatever happens to the buffer change.
- "Upload" and "body" mean one `JsonBody`.
- **Follow-up:** `designs/minimize_reqwest.md` reduces the code once this document is done. Do not start it early.

## 1. Problem

All bodies built by one `BodySerializer` and its clones take output buffers from one pool. So one body can stop another from sending.

Observed with release-build uploads of about 50 MB over plain HTTP/1.1 to a local server, hyper 1.13.0, 32 KiB buffers. Two uploads shared a serializer, and the server never read the first one:

| Shared buffers | Second upload within 3 s |
|---|---|
| 2, 3, 4, 8 | Sent only its request headers |
| 9 to 14 (two runs) | Same |
| 15, 16 (two runs) | Completed |

**One stalled upload held 14 buffers.** With vectored writes, hyper queues body chunks until it reaches a limit on their number (16) or their total size. The likely split, worked out from those limits and not measured, is 13 chunks in hyper and one in the body's reply channel. The figure depends on the transport. Hyper uses a different write strategy on connections without vectored writes. TLS and HTTP/2 were not tested.

Separately, without any stall, a body that returns a buffer can take it again before a woken waiter runs. In runs with about 200 MB uploads, one buffer and two uploads left the second idle until the first finished.

Allowing "one buffer per concurrent upload" does not fix this, and the current rustdoc and base spec are wrong to suggest it. Changing which waiter is woken does not fix it either: `acquire` hands a free buffer to any caller, and a stalled body never returns what it holds.

## 2. Goals and Non-Goals

### Goals

1. **No competition for buffers.** No body ever waits for a buffer that another body, or another body's frames, holds.
2. **Output memory stays independent of payload size.** Each body allocates at most `buffer_count` buffers of `buffer_size` bytes.
3. **No public signature changes.** `buffer_count` changes meaning (§3.2).

### Non-Goals

- A limit on total output memory across bodies (§3.3).
- Forcing a transport to release frames, or cancelling an upload the transport still holds (§3.3).
- Managing the application's memory or requests. The library adds no semaphore, global budget or admission control.
- Reusing buffers across requests, including through a recycling cache.
- `wasm32` support for the `reqwest` feature (§3.5).
- Isolation between bodies that share a worker thread. A blocking `Serialize` or `Drop` still stalls them.
- Changes to `ser.rs` (apart from the §3.5 changes), `worker.rs` production code, the exchange protocol, worker-pool ownership, `DEFAULT_BUFFER_COUNT` or `DEFAULT_BUFFER_SIZE`.

## 3. Design

### 3.1 Ownership

A `BodySerializer` holds **settings and workers**, not buffers:

```rust
#[derive(Clone)]
pub struct BodySerializer {
    buffer_count: usize,
    buffer_size: usize,
    stats: Arc<Stats>,        // test counters only (§3.4)
    workers: LocalPoolHandle, // unchanged
}
```

Each of `to_body`, `to_sized_body`, `to_http_body` and `to_sized_http_body` on it creates a new **lazy** pool for that body. Clones share settings, counters and workers. No two bodies share a pool.

The one-shot functions already create a lazy pool per body. Their behavior does not change.

The pool must stay in an `Arc`. A `ChunkLease` returns its buffer from whichever thread drops it, and a frame may outlive its body. The pool and its buffers are freed when the body and all its leases are gone.

### 3.2 Behavior

- `build()` and `new()` **allocate no buffers**. They still resolve the worker pool, so they can still block and panic as before.
- A body allocates a buffer only when it needs one and has none free, up to `buffer_count`. It reuses them for its whole stream. A payload of one chunk allocates one buffer.
- `buffer_count` means **the most buffers each body may allocate**. Update the doc comments on `buffer_count`, `build`, `new`, `BodySerializer` ("pool of JSON output buffers" is no longer true) and `DEFAULT_BUFFER_COUNT`.
- `build()` keeps its zero checks for `buffer_count`, `buffer_size` and `worker_count`.
- **The pool's free list must start empty** (`Vec::new()`). It currently calls `Vec::with_capacity(buffer_count)`, which would make every body pay for a large `buffer_count` before using it.
- `BodySerializer`'s `Debug` shows `buffer_count`, `buffer_size` and both counters.
- `BodySerializer: Send + Sync + Clone` stays, with its compile-time assertion.

The name `buffer_count` is kept. The `reqwest` feature is unreleased, so no published caller depends on the old meaning. After a release, changing the meaning could silently raise an application's memory use.

### 3.3 Memory bound

For each body, output buffers use at most `buffer_count × buffer_size`: 64 KiB by default.

**There is no total limit.** The total grows with the number of live pools. At the defaults, 100 can use up to 6.25 MiB and 1,000 up to 62.5 MiB. These figures exclude `T`, tasks, channels, nesting boxes and other per-body overhead.

#### Who manages what

| | Responsibility |
|---|---|
| Library | Limits each body's output buffers. `BodySerializerBuilder::buffer_count` and `buffer_size` set the number and size of buffers **per transfer**. The one-shot functions use the defaults. |
| Application | Manages total memory, including how many transfers are live, and manages its requests: timeouts, cancellation and concurrency. |

The application must plan for one caveat: **reqwest and hyper may hold on to a stalled connection's buffers, and its value, after the request has ended on the application's side.** The library adds nothing to manage this: no permit or budget, no idle timeout and no forced release.

#### How long buffers and values live

A frame is a `Bytes` that **owns** its `ChunkLease`. The buffer returns only when every holder of that `Bytes` drops it. The value `T` lives in the producer, which drops it after producing the last chunk, or once it sees that the body is gone.

**`send()` does not mark the end of an upload.** It resolves when the response headers arrive, and the connection runs separately. So both can outlive the request:

| Holder | When | What stays alive |
|---|---|---|
| Transport, normal case | Chunks queued after the body's last frame | Buffers, briefly, until written. Reasoned from the frame ownership, not measured. |
| Transport, server stops reading and keeps the socket open | See the table below | Buffers. Also the body, and so `T`, if the last chunk has not been produced. |
| Application or middleware keeping a frame | Custom consumers, body wrappers that retain data | Those buffers |
| A worker stalled by a blocking `Serialize` or `Drop` | A lease already queued to a cancelled body | That buffer, and `T` |

Observed over plain HTTP/1.1 on a local server (reqwest 0.13.5, hyper 1.13.0), with the §3 prototype, about 50 MB of JSON, four buffers per body and a server that read only the request headers. In every case all four buffers and `T` **were still alive** at each step, including about 3 s after the last client-side action:

- the server replied 200 with keep-alive, `send()` returned, and the response was dropped (with and without a 1 s client timeout);
- the server replied 413 with `Connection: close` but left the socket open;
- the `send()` future was aborted;
- `send()` failed with a client timeout.

Dropping the `Client` afterwards did not release them. **They were released when the server closed the socket.** A control without midiserde (a hand-written `http_body::Body`) was still held, with its unsent frames, 30 s after an abort or a timeout followed by dropping the client. So the retention comes from the transport. Not tested: HTTP/2, TLS, TCP-level timeouts, other operating systems, and runtime shutdown. Do not claim the retention is permanent.

**This is allowed.** The transport still holds the bytes it was given, so the library cannot reuse or free that memory under it. Copying each chunk would not remove the memory: the transport would hold the copy, and the pool would no longer limit how much is queued.

What per-body buffers change is **who is affected**: retained buffers cost memory, but no longer block other uploads. The retained `T` may be far larger than the buffers (in the test, about 50 MB against 133 KB). The shared-pool design retains `T` the same way.

The rustdoc must state:

- what the two settings control, and that the limit is per transfer, with no total limit;
- that the application manages total memory and its requests;
- the caveat: `send()` returning, failing, timing out or being cancelled does **not** mean the upload's buffers and value are free. On a stalled connection, reqwest and hyper may keep both. So limiting only the requests in flight does not limit memory.

Describe the retention as observed behavior of the transport. Do not promise when it ends, and do not recommend a memory-limiting pattern.

A larger `buffer_count` raises what a slow upload can retain. In the §1 test, hyper kept taking buffers until the body held 14.

### 3.4 Test counters

`__pending_count()` and `__alloc_count()` keep their names and stay hidden. They become **running totals over every body built by this serializer and its clones**:

- `__pending_count`: calls to `acquire` that returned `None`.
- `__alloc_count`: buffers ever allocated. It is not a count of live buffers, and it never goes down.

Both atomics move into a `Stats` struct in `pool.rs`. The pool has no counters of its own:

```rust
#[derive(Default)]
pub(crate) struct Stats {
    pending: AtomicUsize,
    alloc: AtomicUsize,
}

impl Stats {
    pub(crate) fn pending(&self) -> usize;
    pub(crate) fn alloc(&self) -> usize;
}

impl BufferPool {
    /// A pool with its own new `Stats`.
    pub(crate) fn lazy(count: usize, size: usize) -> Arc<Self>;
    /// A pool that adds to `stats`.
    pub(crate) fn lazy_with_stats(count: usize, size: usize, stats: Arc<Stats>) -> Arc<Self>;
}
```

`BodySerializer` uses `lazy_with_stats`. The one-shot functions and unit tests use `lazy`, whose signature does not change, so **no test call site needs a new argument**: `eager` becomes `lazy`. The `#[cfg(test)]` methods `BufferPool::pending_count` and `alloc_count` read the pool's `Stats`, which in a `lazy` pool counts that pool alone.

### 3.5 No `wasm32`

Streaming is not practical on `wasm32`, where the current code only buffers the whole JSON string. For now, the `reqwest` feature **does not build on any `wasm32` target**. The rest of the crate is unaffected.

- **`lib.rs`:** declare the module only for other targets, and fail with one clear message:

  ```rust
  #[cfg(all(feature = "reqwest", target_arch = "wasm32"))]
  compile_error!("midiserde's `reqwest` feature does not support wasm32. Enable it only for other targets.");

  #[cfg(all(feature = "reqwest", not(target_arch = "wasm32")))]
  #[cfg_attr(docsrs, doc(cfg(feature = "reqwest")))]
  pub mod reqwest;
  ```

- **`Cargo.toml`:** move `itoa`, `reqwest` and `zmij` into the target table with `bytes`, `http-body`, `tokio` and `tokio-util`, and make its condition `cfg(not(target_arch = "wasm32"))`. Otherwise, on `wasm32-wasip1`, dependency errors appear instead of the message.
- **Remove `reqwest` from the `full` feature.** `full` built for `wasm32-unknown-unknown` in v0.1.2 and builds at `02d0bb1`; it must keep building. `--all-features` will fail on `wasm32`, as intended.
- **Delete the fallback:** the stub `BodySerializer`, every `wasm32` condition and fallback branch in `src/reqwest/`, and the rustdoc about it. Also delete the `not(target_arch = "wasm32")` guard at the top of `tests/reqwest_slow_consumer.rs`. Add no `allow(dead_code)`.
- **`ser.rs`:** remove the module-level `cfg_attr(.., allow(dead_code))` and the three on items. Mark `to_string`, `StringSink` with its `Sink` impl, and `push_utf8` `#[cfg(test)]`; only tests use them. (Checked: with the allowances removed and only `to_string` gated, Clippy rejects `StringSink` and `push_utf8`.)
- **Run `reqwest` tests with `--all-features` from now on.** With `--features full` they are compiled out, and the command **passes while running no tests**. Update the "Run:" comments in `tests/reqwest.rs`, `tests/reqwest_slow_consumer.rs` and `tests/compiletest.rs`.
- **Docs:** say that `reqwest` does not support `wasm32` in the **crate** documentation in `lib.rs`, in `CHANGELOG.md`, `docs/src/changelog.md`, and in the feature tables in `README.md` and `docs/src/guide.md`. Do not write it in `src/reqwest/`, where W's search allows no mention. Also fix the description of `full` wherever it implies `reqwest` is included.
- **Advice for dependents:** a crate that also targets `wasm32` should enable `reqwest` only in a target-specific dependency table. **This needs Cargo's feature resolver 2 or later.** State both in `README.md` and `docs/src/guide.md`. Checked with throwaway consumer crates that depend on midiserde once plainly and once, with `reqwest`, under `cfg(not(target_arch = "wasm32"))`:

  | Consumer | `wasm32-unknown-unknown` | Native |
  |---|---|---|
  | Edition 2021 package (resolver 2 by default) | builds | builds |
  | Virtual workspace with `resolver = "2"` | builds | builds |
  | Edition 2018 package (resolver 1 by default) | **fails** with the `compile_error!` | builds |
  | Virtual workspace with no `resolver` key, edition 2021 member | **fails**: Cargo warns that it defaults to resolver 1 | builds |

- **Fix the redundant link target** on line 1 of `src/reqwest/mod.rs`. The gate's documentation check treats warnings as errors, and at `02d0bb1` this is what fails it.

**W has been rehearsed** in a throwaway copy of `02d0bb1`, including deletion of the fallback: 15 `not(wasm32)` attributes and 8 fallback items or blocks in `mod.rs`, plus the `ser.rs` changes and the slow-consumer guard. Several item doc comments also mention `wasm32` and need editing. The "Run:" comments, changelogs, `README.md` and the guide were **not** rehearsed. After that, every gate command passed, with 208 native tests; both negative checks failed with only the message above (plus Cargo's summary line); and `cargo deny` and W's search passed. Removing the native attributes leaves some bare blocks inside functions. They pass Clippy; unwrapping them is optional. Rehearsal is not a substitute for W's own checks.

`tests/reqwest_compile/fail_not_send.stderr` names `src/reqwest/mod.rs` without line numbers, so editing that file does not by itself change the expected output.

## 4. Evidence So Far

A throwaway prototype of §3.1 changed only `mod.rs` and `pool.rs` and left waiting and waking alone:

- In the §1 test, the second upload completed with 1, 2 and 4 buffers per body.
- `cargo test --all-features`: 207 passed, 1 failed. The failure was the `__alloc_count() == 2` assertion in `pool_reused_sequentially_and_concurrently`.
- The slow-consumer test passed unchanged, although its buffer is now allocated inside the measured window.
- Clippy failed because `eager`, `pending_count` and `alloc_count` were no longer used outside tests.

It did not make the free-list change in §3.2, measure speed, run Miri or build for wasm.

## 5. Pool Simplification (moved)

Moved to `designs/minimize_reqwest.md`. This document does not change `body.rs` or how the pool waits and wakes. The base spec's known issue, an old waker dropped while the pool is locked, stays open until that work.

## 6. Verification

Work through the lists for the milestone you are in. "Hold" means keep the `Bytes` of a frame alive.

### 6.1 Isolation tests (`tests/reqwest.rs`, real workers)

These are the point of the change. **Write them first and confirm that each one fails for the expected reason while the pool is still shared.** A test that passes there proves nothing. Every wait needs a timeout, so a failure does not hang.

1. **Held frames, no network.** One serializer, `worker_count(1)`, `buffer_count(1)`, `buffer_size(8)`. Take one frame from body A and hold it. Body B, from a clone of the serializer, must stream to completion. Then release the frame and finish A, comparing both outputs byte for byte.
2. **Many stalled bodies.** A new test with a new name, modeled on `stalled_bodies_leave_one_buffer_for_the_rest`, which sizes the shared pool as `STALLED + 1`. Use `buffer_count(1)`: three bodies each hold a frame, and eight others must complete. Then finish the three. **Leave the old test in place in M0**, so the baseline keeps its coverage, and delete it in M1.
3. **Stalled upload over HTTP.** A multi-thread Tokio runtime, `buffer_count(2)`, and one listener. Send both bodies with `client.post(url).body(ser.to_body(value))`, so they are chunked. Do not use `to_sized_body`: its length pass would also run A's iterator and add to the element count below.
   - **Client:** build it with `no_proxy()` and **no timeout**. Do not use the `client()` helper: its 5 s timeout would end A and free its buffers.
   - **A's value:** 50,000 strings of 1,000 bytes, in a test type whose `Seq` iterator increments an `Arc<AtomicUsize>` for each element it yields.
   - **Which connection is which:** start A and accept its connection **before** starting B. The first accepted socket is A's. Never read from it, and keep it open.
   - **Stall signal:** wait until A's element count is above zero and has not changed for 500 ms, within 10 s. Assert it is below 50,000. This uses no library counter, so it survives the later removal of the counters. A fixed sleep is not enough.
   - **B:** 1,000 strings of 1,000 bytes. Accept the second connection, decode the chunked body (the existing `read_http` helper does this), compare it **byte for byte** with `json::to_string`, and respond. B's `send()` must succeed. All of this within 10 s.
   - **A was stalled throughout:** after B, A's request is not finished and its element count has not changed.
   - **Release:** drop A's server socket. A's request must fail, and its value must be dropped (the count's `Arc` returns to one reference), within 10 s (§3.3).
   - **On failure:** keep the sockets and tasks in locals of the test. A panic then closes the sockets and drops the test's runtime. Aborting A's task alone does not release its upload (§3.3).

   A prototype of this test **failed 20 of 20 runs on `02d0bb1` and passed 20 of 20 with per-body pools, in both debug and release builds.** A passing run took under a second. That was one macOS machine. The test assumes A's payload is far larger than what the sockets and hyper can absorb. Where that does not hold, A never stalls and the stall-signal assertion fails, so the test cannot pass without a stall. If that happens, report the platform and do not weaken the assertion.

Test 3 must pass 20 runs in a row, run **by itself** so that parallel tests do not disturb it. `--exact` needs the module path; without it, Cargo runs **no** tests and reports success:

```sh
for i in $(seq 20); do
  cargo test -p midiserde --all-features --test reqwest enabled::TEST_NAME -- --exact || break
done
```

Check that each run reports **1** test passed.

### 6.2 Per-body ceiling

With `buffer_count(K)` for K in {1, 2, 4}, and a payload longer than `(K + 1) × buffer_size`: take and hold K frames. The next poll must stay `Pending`, `__alloc_count()` must be K and `__pending_count()` must have risen. Dropping one held frame **from another thread** must wake the body, with a real waker and a timeout, and the stream must then finish with the right bytes.

Also check two bodies from one serializer, each holding K frames: `__alloc_count()` is `2K`.

And lock in the empty free list (§3.2): with `buffer_count(usize::MAX)`, build a serializer **and stream one small body to completion**. Calling only `build()` proves nothing, because it creates no pool. (In a prototype that still reserved the list, `build()` passed and creating a body panicked with "capacity overflow".)

### 6.3 Existing tests to change in M1

| Test | Change |
|---|---|
| `pool_reused_sequentially_and_concurrently` | Rename, for example to `one_serializer_serves_sequential_and_concurrent_requests`. Keep all 28 requests and check every received body, which the current test collects but only counts. The first 20 arrive in order: compare them in order. The last 8 are concurrent: sort the received and expected bodies, then compare. `__alloc_count()` is 0 after `build()` and **exactly 28** at the end: each body fits one frame, so each acquires one buffer. (A prototype gave 28 in 30 of 30 runs.) |
| `stalled_bodies_leave_one_buffer_for_the_rest` | Delete it. §6.1 test 2 replaces it. |
| `src/reqwest/tests.rs`, `worker.rs`, `fuzz.rs`, and the test module in `pool.rs` | Replace `BufferPool::eager` with `lazy`, and delete `eager`. |
| `panic_returns_buffer_to_pool` | It reads `alloc_count()` before any acquire, which is now 0. Read it after the first acquire. |
| `fuzz.rs` `check` | Replace `alloc_count() == buffer_count`. The driver holds frames until the pool is full, so the exact value is `min(expected.len().div_ceil(buffer_size), buffer_count)`. |

Mark `BufferPool::pending_count` and `alloc_count` `#[cfg(test)]`; production code reads `Stats`. `tests/reqwest_fuzz.rs` and `tests/reqwest_slow_consumer.rs` should need no assertion changes. Correct comments that speak of a shared pool. **Do not change the slow-consumer memory thresholds** (§7).

Keep `woken_waiter_dropped_without_repoll` and `panicking_waker_does_not_strand_the_others`: the pool still has a waiter queue.

### 6.4 Pool unit tests (moved)

Moved to `designs/minimize_reqwest.md` with the pool change.

### 6.5 Throughput

`examples/stream_throughput.rs` drops each frame before polling again, so each body uses one buffer. It measures handoff and allocation cost, **not** how hyper uses several buffers.

Lost reuse matters most for short bodies, and the current harness has none. In M0, **before changing any buffer code**, add a `small` run. It cannot use the `measure!` macro, which spawns every body at once, so write it as its own function:

- **Payloads:** 10,000 of `vec!["a".repeat(1020)]`, which is 1,024 bytes of JSON each, all built before the clock starts.
- **Concurrency:** split them into 16 lists of 625 and spawn 16 tasks. Each task builds one body, drains it, and only then builds the next. This caps bodies in flight at 16 without new dependencies.
- **One serializer,** configured like the other runs.
- **Keep two assertions:** the total byte count equals the sum of `serialized_len`, and `__pending_count()` is 0.
- **Output:** one line with `shape=small`, the body count, bytes, wall time, bodies per second, MiB per second and the pending count. No per-body rows.
- **Allocations:** add a counting global allocator to the example. Over the timed part of the `small` run, also report heap allocations per body and bytes requested per body. Count from the first spawn to the last join. The allocator needs `unsafe`, which is fine in an example.

Wall time for this run is mostly the cost of 10,000 tasks, so it may not show the effect of lost reuse. The allocation figures should. If a time difference is within the spread of the baseline runs, report it as **inconclusive**, not as no cost.

Keep `BUFFER_COUNT = 32` so that baseline and later runs use the same settings. It stops the shared pool from being a bottleneck on the baseline. After M1 it is a per-body limit that this harness never comes near, since each body uses one buffer. Say so in the header comment, which now describes a shared pool.

Run the harness five times on the baseline and five times after M1, in release mode, on the same idle machine, with `STREAM_WORKERS` unset. Report the median and range of every run type, the core count and the commit.

**If you compare two checkouts or copies, give each its own Cargo target directory.** When copies share one, Cargo can treat the library built from one copy as up to date for the other, and silently test the wrong code. This happened while preparing this document.

## 7. Milestones

Each milestone is one commit that passes the **gate**:

```sh
cargo fmt --all --check
cargo test --all-features
cargo clippy --all-features --all-targets -- -D warnings
cargo clippy -p midiserde --target wasm32-unknown-unknown --features full -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p midiserde --all-features --no-deps
cargo +nightly miri test -p midiserde --features reqwest --lib reqwest::
MIRIFLAGS="-Zmiri-tree-borrows" cargo +nightly miri test -p midiserde --features reqwest --lib reqwest::
```

**One allowed deviation:** the slow-consumer test's heap thresholds (peak, leftover and flat samples) are measurements under §8. If only those assertions fail, record the values, report them and continue. Do not edit the thresholds or disable the test. They are among its last assertions, but a failure stops at the first one, so also record its printed summary line, which has all the values. Its length, digest and backpressure checks must still pass.

Commit only if the maintainer has asked for commits.

**Baseline** means the tree after W, with M0's harness change, and with no buffer change.

**W: Drop `wasm32`.** Make the §3.5 changes, before M0, so that later milestones maintain no fallback. W is independent of the experiment: it is its own commit, can be merged without M0 to M3, and stays if the buffer change is rejected. At `02d0bb1`, the gate's `wasm32` line passes already, and its documentation line fails on the redundant link that W fixes.
Check the two negative `wasm32` builds below **first**, as soon as `lib.rs` and `Cargo.toml` are changed.
*Done when:* the gate passes with as many native tests as before; `cargo check -p midiserde --target T --features reqwest` **fails** with the §3.5 message as its only compiler error, for `T` = `wasm32-unknown-unknown` and `wasm32-wasip1`; `grep -rn wasm32 midiserde/src midiserde/tests midiserde/examples` finds only lines in `lib.rs`; and `cargo deny --all-features check licenses bans sources` passes, since dependencies moved.

**M0: Baseline.** Add the `small` run and record baseline throughput (§6.5). Run the slow-consumer test five times, in the **debug** profile as the command below does, and record each summary line and its **margin to each threshold**: `peak_delta` below 131,072 bytes, `live_delta` below 32,768, the spread of `samples` (largest minus smallest) below 65,536, and `ticks` at least 150. Run it the same way after M1.

```sh
cargo test -p midiserde --all-features --test reqwest_slow_consumer -- --nocapture
```

For reference, five debug runs each on a rehearsed W tree and on the per-body prototype, on one macOS machine, gave:

| | After W | Per-body prototype | Limit |
|---|---|---|---|
| `peak_delta` | 14,655 | 47,639 | < 131,072 |
| `live_delta` | 0 | 0 | < 32,768 |
| Sample spread | 0 to 16 | 0 to 16 | < 65,536 |
| `ticks` | 399 | 399 | ≥ 150 |

The rise in peak, 32,984 bytes, is about the one 32 KiB buffer now allocated inside the measured window. Release runs gave the same peaks. Your numbers may differ.

Write the §6.1 tests, each marked `#[ignore = "fails until M1"]`. Run them with `cargo test -p midiserde --all-features --test reqwest -- --ignored`, and record how each fails while the pool is still shared. Each must fail because the second body cannot progress: a timeout, not a compile error or a broken helper. Because they are ignored, M0 passes the gate and can be committed or left uncommitted with no stashing.

**M1: One pool per body.** Make the §3 changes: `mod.rs`, plus `Stats`, the empty free list and the removal of `eager` in `pool.rs`. Do not change `body.rs`, or how the pool waits and wakes. Remove the `#[ignore]` from the §6.1 tests, add the §6.2 tests and make the §6.3 changes. Rewrite the comments that this makes false: the module documentation in `pool.rs` ("wakes every body", the `O(W²)` note), the "eager" note on its `unallocated` field, the slow-consumer comment ending "unless the pool has no spare", and the harness header. Also make the §3.2 doc-comment updates here, on `BodySerializer`, `new`, `build`, `buffer_count` and `DEFAULT_BUFFER_COUNT`, and on the two hidden counter methods (§3.4). The **module-level** rustdoc stays out of date until M2. That is accepted, since nothing is released in between. The pool still supports several waiters until the follow-up document; say that only one body now uses it.
*Done when:* the gate passes and §6.1 test 3 passes 20 runs in a row.
**This is the experiment.** Run the throughput comparison now as well, and report as in §8. Then stop, so the maintainer can look at the results before M2.

**M2: Buffer documentation.**

1. Rustdoc: describe per-body buffers, everything §3.3 says the rustdoc must state, and what is still shared (workers). **Remove** the "one buffer for each upload" advice, the wake-all paragraph and every mention of a shared buffer pool. Keep the warnings about worker stalls, the shared worker pool and per-body overhead.
2. Rustdoc on holding frames: holding all of a body's buffers stalls **that body**. So `Body::collect` waits forever when the output needs more than `buffer_count` frames. This is still true, including for `to_body`.
3. Rustdoc on per-body overhead, in the same paragraph as the buffer limit: say "several KiB per body". Remove the reference to a prototype and the claim that the figure excludes the value.
4. `CHANGELOG.md` and `docs/src/changelog.md`: add to the `reqwest` entry that output buffering is limited per body, with no total limit.
5. Base spec: add a note under its title that this document replaces the parts listed in §9. Do not rewrite it.

*Done when:* the gate passes, and so do:

```sh
ARBTEST_BUDGET_MS=2000 cargo test -p midiserde --all-features --test reqwest_fuzz
ARBTEST_BUDGET_MS=2000 cargo test -p midiserde --all-features --lib reqwest::fuzz
cargo test -p midiserde --all-features --test reqwest_slow_consumer -- --nocapture
cargo deny --all-features check licenses bans sources
```

**M3: Stack-size documentation.** From the review of `02d0bb1`, and unrelated to buffers. Its own commit, **after M2** because both edit the module rustdoc. It stands whether or not the buffer change is kept.

- Worker stacks use Rust's default for spawned threads, not a platform default. It is normally 2 MiB. The `RUST_MIN_STACK` environment variable changes it; set it before the program starts, because later changes may be ignored. Quote no test figures in the rustdoc. (Checked once, in a release build: a value 100,000 levels deep crashed by default and worked with `RUST_MIN_STACK` at 64 MiB.)

*Done when:* the gate passes.

A Rust 1.85 build remains a check to run before release. It is not part of this work.

---

## 8. What to Observe and Report

We are still learning how this design behaves, so **no speed or memory figure passes or fails this work**. Report what you see, including surprises. The maintainer decides what it means, and whether any of it should become a gate later.

Report after M1:

- each §6.1 test failing on the baseline and passing after;
- throughput for every run type, baseline beside new: median, range, and the change in percent. Point out changes larger than the spread of the baseline runs;
- the slow-consumer summary lines and margins, before and after, and any threshold crossed or nearly crossed;
- for the `small` run, allocations and bytes per body, before and after;
- anything that behaved differently from what this document says, and anything that needed a change to it.

An isolation test that still fails after M1 is a **functional** failure, not a deviation: M1 is not done. Report what the test shows about the cause.

Do not add a buffer cache, change a default or change the exchange protocol to improve the numbers.

---

## 9. What This Replaces in the Base Spec

| Base spec | Change |
|---|---|
| §1 Goal 4 | The bound is per body, with no total limit (§3.3). |
| §2, the `pool.rs` row; §7.2 | Each body has its own pool (§3). The fairness paragraph with its proposed follow-up and the "one buffer per concurrent upload" advice no longer apply. |
| §6.2 | `new()` and `build()` allocate nothing. `buffer_count` is per body. The counters are totals. |
| §8.3, buffer bullets | Held frames stall only their own body. A stalled worker's queued leases no longer delay bodies on other workers through the buffers. |
| §2, §5.1, §6.1 to §6.4, §7.1 and §10, wherever they cover `wasm32` | No `wasm32` support, no fallback, and `reqwest` is not in `full`. Commands that run `reqwest` tests with `--features full` use `--all-features` (§3.5). |
| §9.1, pool-sharing cases; §9.2, concurrency and same-pool cases; §9.4, allocation count | §6 here. |
| §10 M0 and M5, buffer configuration | §6.5 here. One serializer per run still applies, and 32 is now a per-body limit. |
