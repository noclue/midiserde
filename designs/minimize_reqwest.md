# Specification: A Small Streaming JSON Body

## 0. How to Read This Document

- **Starting point:** commit `ab5a71a`, the end of `designs/per_upload_buffers.md` (the "buffer spec"). At that commit the gate passes with 213 tests.
- **Precondition, done by the maintainer:** before S0, this document and the buffer spec are committed on top of `ab5a71a`, so every reference below resolves. The implementer starts from that commit. It changes only `designs/`, so the code is still `ab5a71a`. An earlier, uncommitted draft of this document is void.
- **Precedence:** this document wins over the buffer spec, which wins over `designs/stream_serializer.md` (the "base spec"). §9 lists what it replaces. Everything an implementer needs is in this document; the other two are background.
- **Purpose:** midiserde follows miniserde in staying small. The library serializes a value into an HTTP body and nothing more. The consumer drives the rest: client or server, headers, timeouts, concurrency and total memory.
- Speed, memory and code size are **observed and reported, not gated** (§8). Tests of correct behavior must pass.
- **Separate plan, not this one:** `README.md`, `docs/src/guide.md`, both changelogs, the examples' design, the version number and a Rust 1.85 check. Until that plan is done, those files still describe the `reqwest` feature, and nothing is released. Here, the rustdoc is kept accurate, and `examples/stream_throughput.rs` changes only so that it builds and measures the same things.
- **Compatibility:** the `reqwest` feature was added after 0.1.2 and is listed under "Unreleased" in the changelog. No published version has it, so renaming it and removing its API break no user, and no alias is needed.

### Terms

| Term | Meaning |
|---|---|
| Module | `src/reqwest/` today, `src/stream/` after S1. Paths below use the S1 name. |
| Harness | `examples/stream_throughput.rs`. Its runs are `strings` and `numbers`, each in the shapes `single` (one 50 MiB body), `equal` (16 of them at once) and `mixed` (16 of mixed sizes), plus `small` (10,000 bodies of 1 KiB, at most 16 in flight). |
| Detached body | `JsonBody::detached`, a `#[cfg(test)]` constructor that returns the body and its producer future, which the test polls by hand on one thread. |
| Gate | The commands in §7.1. |
| Stalled-upload test, isolation tests, ceiling tests | Named in §7.2. |

## 1. End State

### 1.1 What the crate offers

One feature, `stream`, and one module, `midiserde::stream`. Its public items:

| Item | Notes |
|---|---|
| `serialized_len(&T) -> u64` | Unchanged. |
| `to_body(value) -> JsonBody`, `to_sized_body(value) -> JsonBody` | One-shot: default settings, shared workers. They now return `JsonBody`. |
| `JsonBody` | `http_body::Body<Data = Bytes, Error = StreamError>`, `Send + Sync + Unpin`. |
| `StreamError` | Unchanged. |
| `BodySerializer` | `new`, `Default`, `builder`, `to_body`, `to_sized_body`. `Clone + Send + Sync`. |
| `BodySerializerBuilder` | `buffer_count`, `buffer_size`, `worker_count`, `build`. Unchanged meanings and panics. |
| `DEFAULT_BUFFER_COUNT`, `DEFAULT_BUFFER_SIZE`, `MAX_DEFAULT_WORKER_COUNT` | Unchanged. |

### 1.2 What goes

| Removed | Step | Notes |
|---|---|---|
| The `reqwest` dependency and feature | S1 | reqwest becomes a dev-dependency. |
| `RequestBuilderExt` and its four methods, `attach_json`, `set_json_content_type`, `is_json_media_type`, `is_mime_token` | S1 | The consumer sets headers. reqwest's `RequestBuilder::body` adds no header itself; the transport sets `Content-Length` from the body's exact `size_hint` when it sends a sized body, which still works. A stale `Content-Length` arises only from `.multipart()` or a header the caller set. |
| Everything that returns `reqwest::Body` | S1 | `BodySerializer::to_http_body` and `to_sized_http_body` are renamed `to_body` and `to_sized_body`, replacing the reqwest versions. |
| `pub use crate::Shared` in the module | S1 | `midiserde::Shared` stays. No test imports the module path. |
| `__pending_count`, `__alloc_count`, `Stats`, `BodySerializer.stats`, `BufferPool::lazy_with_stats`, `BufferPool::pending_count`, `BufferPool::alloc_count`, the two counter fields in `BodySerializer`'s `Debug` | S2 | Tests check behavior instead (§4). |
| `pool.rs`: `BufferPool`, `ChunkLease`, free list, waiter queue, wake-all, `WakeRest`, body ids, `deregister`; `JsonBody`'s `Drop` impl; `body_id` in `JsonBody`'s `Debug` | S3 | A semaphore per body (§5). |
| `initial_cap` and its capacity `debug_assert` | S3 | Only meaningful for reused buffers. |

### 1.3 What stays

Thread pinning, the producer, the demand-driven exchange (one job and one reply channel of capacity 1), sized bodies and their length check, `worker_count` with dedicated and shared worker pools, the `wasm32` exclusion (worker threads need OS threads), the per-body buffer limit and the isolation it gives, and `#![deny(unsafe_code)]`.

### 1.4 Out of scope

Defaults, the exchange protocol, `ser.rs`, worker ownership, a total memory limit, admission control, buffer caching, and everything in the separate plan (§0).

## 2. S0: Baseline

On the precondition commit (code identical to `ab5a71a`), with no code change, record the S0 column of §8. No commit.

## 3. S1: Drop reqwest

### 3.1 Manifest

- `[features]`: `stream = ["dep:bytes", "dep:http-body", "dep:itoa", "dep:zmij", "dep:tokio", "dep:tokio-util"]`. Delete `reqwest`. `full` still excludes `stream`; update its comment to say `stream` and `--all-features`.
- `[target.'cfg(not(target_arch = "wasm32"))'.dependencies]`: delete `reqwest`. Update the comment above it to name `stream`.
- `[dev-dependencies]`, added:

  ```toml
  reqwest = { version = "0.13", default-features = false }
  hyper = { version = "1", features = ["server", "http1"] }
  hyper-util = { version = "0.1", features = ["tokio"] }
  axum-core = "0.5"
  ```

  Not `axum`: its router depends on `matchit`, licensed `MIT AND BSD-3-Clause`, which `deny.toml` rejects. `axum::body::Body` is a re-export of `axum_core::body::Body`, so testing that type tests what an axum handler returns. A throwaway crate with exactly these three server-side dependencies passed `cargo deny check licenses bans sources` with the repo's `deny.toml`. If `cargo deny` fails anyway, stop and report; do not edit `deny.toml`.
- `[[example]] stream_throughput`: `required-features = ["stream"]`.
- `Cargo.lock` changes. That is expected.

### 3.2 Source

- **Rename** `src/reqwest/` to `src/stream/` (`git mv`).
- **`lib.rs`:** `#[cfg(all(feature = "stream", not(target_arch = "wasm32")))]`, `doc(cfg(feature = "stream"))`, `pub mod stream;`. The `compile_error!` becomes `"midiserde's `stream` feature does not support wasm32. Enable it only for other targets."`. In the crate docs' feature list, the entry becomes `**stream** — [`stream`]: streaming JSON serialization into an `http_body::Body`. Requires Rust 1.85. It does not support `wasm32`.`, and `full` becomes "all of the above except `stream`".
- **`src/stream/mod.rs`:** delete the items in §1.2 for S1. Line 1 of the module docs becomes `//! Streaming JSON serialization into an [`http_body::Body`].`, and "Requires the `reqwest` feature" becomes "Requires the `stream` feature". The free functions become `JsonBody::spawn(value, pool, None/Some(len), worker::shared_workers())` without `reqwest::Body::wrap`.
- **`src/stream/tests.rs`:** delete `content_type_keeps_json_types_only` and the `reqwest` import it uses. Update the Miri "Run:" comment to `--features stream --lib stream::`.
- **`src/stream/fuzz.rs`:** `#[path = "../../tests/support/stream_fuzz_gen.rs"]`.

### 3.3 Rustdoc

In the module docs (`//!` in `src/stream/mod.rs`):

- Delete the paragraphs about framing headers being replaced, `try_clone`, redirects and retries, and `Content-Type`. Keep: chunked versus sized framing comes from whether the body has an exact `size_hint`; the sized pass walks the value twice; a length change ends in `StreamError::LengthMismatch`.
- Add one sentence: "`JsonBody` works with any consumer of `http_body::Body`, such as `reqwest` or `axum`." Then add exactly these two examples. Neither the sentence nor the examples use intra-doc links. The outer four-backtick `text` fence below is only presentation: paste what is inside it.

  ````text
  ```no_run
  # async fn example(client: reqwest::Client, value: Vec<u32>) -> Result<(), reqwest::Error> {
  use midiserde::stream::BodySerializer;

  let ser = BodySerializer::new();
  let response = client
      .post("http://localhost:8080/items")
      .header(reqwest::header::CONTENT_TYPE, "application/json")
      .body(reqwest::Body::wrap(ser.to_body(value)))
      .send()
      .await?;
  # drop(response);
  # Ok(())
  # }
  ```

  ```ignore
  // In an axum handler. The `hyper_server_streams_an_axum_body` test covers this.
  ([(CONTENT_TYPE, "application/json")], axum::body::Body::new(ser.to_body(value)))
  ```
  ````

  The first compiles as a doctest under `cargo test --all-features`, because reqwest is a dev-dependency. The second is `ignore` because axum is not a dependency.
- In the section on buffers and values outliving a request, say "the transport" instead of reqwest and hyper. Add that on a server, a client that stops reading has the same effect. Keep that the behavior was observed with hyper over plain HTTP/1.1 and that HTTP/2 and TLS were not tested.
- `to_body` docs: replace "On HTTP/1.1 this is `Transfer-Encoding: chunked`" with "The body has no exact size hint, so an HTTP/1.1 transport sends it chunked." `to_sized_body` docs: replace "sets `Content-Length` from an upfront [`serialized_len`] pass" with "has an exact size hint from an upfront [`serialized_len`] pass, so the transport sets `Content-Length`". Apply the same wording to the module's framing paragraph. The one-shot docs keep their `# Panics` sections.
- **Harness header:** "Drain `BodySerializer::to_http_body`" becomes "Drain `BodySerializer::to_body`". Check the rest of its header comment for the old names.

### 3.4 Tests

**Renames** (`git mv`), then update every `cfg(feature = ...)`, `#[path]` and "Run:" comment to `stream`:

| From | To |
|---|---|
| `tests/reqwest.rs` | `tests/stream.rs` |
| `tests/reqwest_fuzz.rs` | `tests/stream_fuzz.rs` |
| `tests/reqwest_slow_consumer.rs` | `tests/stream_slow_consumer.rs` |
| `tests/support/reqwest_fuzz_gen.rs` | `tests/support/stream_fuzz_gen.rs` |
| `tests/reqwest_compile/` | `tests/stream_compile/` |

In `tests/compiletest.rs`: `cfg(all(feature = "macros", feature = "stream"))` and the `tests/stream_compile/` globs. Regenerate `fail_not_send.stderr` with `TRYBUILD=overwrite cargo test -p midiserde --all-features --test compiletest`, and check that the diff changes only these: the paths (`tests/stream_compile/`, `src/stream/mod.rs`), the module name in the quoted call, the return type in the quoted signature (`-> reqwest::Body` becomes `-> JsonBody`), and the column number and underline widths that shift because `stream` is one character shorter than `reqwest`. In `tests/stream_compile/*.rs`, `midiserde::reqwest::` becomes `midiserde::stream::`.

**Mechanical, in all tests and the harness:** `midiserde::reqwest` becomes `midiserde::stream`; `to_http_body` becomes `to_body`; `to_sized_http_body` becomes `to_sized_body`.

**Attaching a body over HTTP.** Add one helper to `tests/stream.rs` and use it wherever a test sent a body through `RequestBuilderExt`:

```rust
fn post_json(client: &reqwest::Client, url: &str, body: JsonBody) -> reqwest::RequestBuilder {
    client
        .post(url)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(reqwest::Body::wrap(body))
}
```

| Call site today | After S1 |
|---|---|
| `.json_stream(v)` | `post_json(&client(), &url, midiserde::stream::to_body(v))` |
| `.json_stream_sized(v)` | `post_json(&client(), &url, midiserde::stream::to_sized_body(v))` |
| `.json_stream_with(v, &ser)`, in `one_serializer_serves_sequential_and_concurrent_requests` and `http_panic_mid_stream_omits_the_terminator` | `post_json(.., ser.to_body(v))` |
| `.json_stream_sized_with(v, &ser)`, in `expect_http_mismatch` | `post_json(.., ser.to_sized_body(v))` |
| `.body(ser.to_body(v))`, in `stalled_upload_does_not_block_another` | `.body(reqwest::Body::wrap(ser.to_body(v)))`. No `Content-Type`; the test is about buffers. |
| `tests/stream_slow_consumer.rs`, `.json_stream_with(Shared(..), &serializer)` | `.header(CONTENT_TYPE, "application/json").body(reqwest::Body::wrap(serializer.to_body(Shared(..))))`. It has no `post_json`. |

`Content-Type` assertions in the HTTP tests now check the test's own header, so **delete them**. Keep every `Transfer-Encoding`, `Content-Length`, body and error assertion.

**Delete** (they covered only removed code): `stale_framing_headers_do_not_truncate`, `sized_stream_ignores_a_hand_set_content_length`, `custom_content_type_is_preserved`, `previous_body_is_replaced`, `invalid_url_keeps_the_builder_error`, and then the helpers with no callers left: `Bomb` and `drain_wrapped`. `to_body_works_outside_a_runtime` uses `drive` on the `JsonBody` that `to_body` now returns.

**Rename** `json_stream_is_chunked` to `chunked_body_over_http`, and `json_stream_sized_sets_content_length` to `sized_body_sets_content_length`.

**Add** `hyper_server_streams_an_axum_body` to `tests/stream.rs`, inside the existing `enabled` module, `#[tokio::test(flavor = "current_thread")]`:

1. Bind a `TcpListener`. Spawn a task that accepts one connection at a time and serves it with `hyper::server::conn::http1::Builder::new().serve_connection(hyper_util::rt::TokioIo::new(sock), service_fn(..))`. The service answers `/chunked` with `hyper::Response::new(axum_core::body::Body::new(ser.to_body(value)))` and `/sized` with the same using `ser.to_sized_body(value)`, both as `Ok::<_, std::convert::Infallible>`. Use the `sample()` value and a serializer with `buffer_size(16)`, so the response spans several frames.
2. For each path, connect a `TcpStream`, write `GET <path> HTTP/1.1\r\nHost: test\r\nConnection: close\r\n\r\n`, and read the response with the existing `Reader`: `read_headers` (which skips the status line), then `read_body`. Wrap each exchange in a 5 s timeout.
3. `/chunked`: `Transfer-Encoding` is `chunked`, there is no `Content-Length`, and the decoded body equals `json::to_string(&value)` byte for byte. `/sized`: `Content-Length` is `serialized_len(&value)`, there is no `Transfer-Encoding`, and the body is byte for byte equal.

### 3.5 Done when

- The gate and the extra checks pass, with the Miri lines naming `stream` (§7.1).
- Both negative checks fail, each with the new `compile_error!` message as its only `error:` line apart from Cargo's "could not compile" summary:

  ```sh
  rustup target add wasm32-unknown-unknown wasm32-wasip1
  cargo check -p midiserde --target wasm32-unknown-unknown --features stream
  cargo check -p midiserde --target wasm32-wasip1 --features stream
  ```

- `cargo tree -p midiserde --features stream -e normal --prefix none` lists no `reqwest`, `url`, `hyper` or `hyper-util`.
- `grep -rn -i reqwest midiserde/src midiserde/examples` finds only lines of `src/stream/mod.rs` that are inside the reqwest example's fence or are the one sentence naming `reqwest` and `axum`. List every hit in the report, with which of the two it is. Any other hit is stale and must be fixed.
- `grep -rnE 'to_http_body|to_sized_http_body|json_stream|RequestBuilderExt' midiserde` finds nothing.
- `grep -rn wasm32 midiserde/src midiserde/tests midiserde/examples` finds only lines in `lib.rs`.
- `cargo deny --all-features check licenses bans sources` passes.

## 4. S2: Remove the Counters, Against the Current Pool

Done before S3, so the tests no longer depend on how buffers are managed and can check S3 without being edited.

### 4.1 Library

Delete everything §1.2 lists for S2. `BufferPool::lazy` keeps its signature and builds the pool without stats; `BodySerializer::new_pool` calls it. `BodySerializer`'s `Debug` shows `buffer_count` and `buffer_size` and stays `finish_non_exhaustive`.

### 4.2 Tests

| Test | Change |
|---|---|
| `one_serializer_serves_sequential_and_concurrent_requests` | Delete both `__alloc_count` assertions. Keep every request and body comparison. |
| `each_body_is_limited_to_buffer_count` | Rewrite as below. |
| `two_bodies_each_get_their_own_buffers` | Delete the `__alloc_count` assertions. Taking K frames from each body while the other holds K is the check: with a shared pool of K, `take_frame` on the second body panics with "timed out waiting for a streaming body" after 5 s. Say so in a comment, and end with `assert_eq!(held.len(), 2 * count)`. |
| `unbounded_buffer_count_reserves_nothing` | Unchanged. |
| `src/stream/tests.rs`, `woken_waiter_dropped_without_repoll` | Delete the `pending_count() >= 2` line. S3 deletes the test. |
| `src/stream/tests.rs`, `panic_returns_buffer_to_pool` | Delete both `alloc_count` lines. Its pool has one buffer and is shared with the second body, and `drive` panics if a poll is still `Pending` after the producer ran. So the second body finishing proves the buffer came back. Say so in a comment. |
| `src/stream/fuzz.rs`, `drive` | While `held.len() == buffer_count` and the stream has not ended, the poll must be `Pending`: panic on a frame, then release one. With fewer held, `Pending` means the producer has not replied: poll the producer. Keep the progress limit. |
| `src/stream/fuzz.rs`, `check` | Delete the `alloc_count` assertion. |
| `tests/stream_fuzz.rs`, `drive` | The same rule. With fewer held, `Pending` means: `park_until`. Keep its timeout. |
| `tests/stream_slow_consumer.rs` | Delete `pending`, its field in the printed summary, and the `pending > 0` assertion. Its other assertions stay. |
| Harness | Delete both `__pending_count` reads, their assertions, the `pending=` output fields, and the header sentence about `pending=0`. |

**`each_body_is_limited_to_buffer_count`**, for K in 1, 2, 4, with `worker_count(1)`, `buffer_size(8)` and a payload of `(K + 1) × 8` bytes:

1. Take K frames with `take_frame` and keep them.
2. For 500 ms, poll with a `Park` waker: poll, then park until woken or 10 ms pass, then poll again. **Every poll must be `Pending`.** Do not assert that the waker is never woken; Tokio may re-wake a task whose cooperative budget is spent.
3. Clear `park.woke`, drop one held frame on another thread, and wait up to 5 s for `park.woke`.
4. Drop the other held frames, `drive` the body to the end, and compare all bytes with `json::to_string(&payload)`.

**New unit test** `held_frames_block_the_next_acquire`, in `src/stream/tests.rs`, for K in 1, 2, 4, on a detached body with a pool of K buffers of 8 bytes and a payload of `(K + 1) × 8` bytes:

1. Take K frames by alternating `poll_body`, `poll_producer`, `poll_body`, and keep them.
2. `poll_body` is `Pending`. `poll_producer` is `Pending`. `poll_body` is still `Pending`. Had the body acquired a buffer, the producer would have replied.
3. Copy the held frames' bytes out, then drop one frame. `drive` finishes, and the copied bytes followed by the driven ones equal `json::to_string(&payload)`.

### 4.3 Done when

- The gate and the extra checks (§7.1) pass. S2 rewrites both fuzz drivers and the slow-consumer test, so they must run here.
- `grep -rnE "pending_count|alloc_count|Stats\b|lazy_with_stats|\.stats\b" midiserde` finds nothing.
- Record the state of the tests and harness, for S3's check. `target/` is ignored by Git, so this works with or without commits:

  ```sh
  find midiserde/tests midiserde/examples -type f -not -name .DS_Store | sort | xargs shasum > target/s2-tests.sha
  ```

- `each_body_is_limited_to_buffer_count` and `stalled_upload_does_not_block_another` each pass 20 runs in a row, run alone. `--exact` needs the module path; without it, Cargo runs no test and reports success:

  ```sh
  for name in each_body_is_limited_to_buffer_count stalled_upload_does_not_block_another; do
    for i in $(seq 20); do
      cargo test -p midiserde --all-features --test stream "enabled::$name" -- --exact 2>&1 \
        | grep -q 'test result: ok. 1 passed' || { echo "$name failed on run $i"; break; }
    done
  done
  ```

## 5. S3: A Semaphore Instead of a Pool

### 5.1 Idea

Each body allows `buffer_count` live chunks. A `tokio::sync::Semaphore` with that many permits counts them, polled through `tokio_util::sync::PollSemaphore` (no extra `tokio-util` feature). A frame owns its chunk and the chunk's permit; when the transport drops the frame, the permit returns and Tokio wakes the body. Every chunk is a new `Vec`. Nothing is reused; the allocator recycles.

### 5.2 Code

`pool.rs` is deleted. In `body.rs` (names may differ, behavior may not):

```rust
/// One chunk of output. Its permit returns when the frame that owns it is dropped.
pub(crate) struct Chunk {
    pub(crate) buf: Vec<u8>,
    _permit: OwnedSemaphorePermit,
}

impl AsRef<[u8]> for Chunk {
    fn as_ref(&self) -> &[u8] {
        &self.buf
    }
}

// JsonBody, replacing `pool` and `body_id`:
permits: PollSemaphore,
buffer_size: usize,

// constructor:
permits: PollSemaphore::new(Arc::new(Semaphore::new(count.min(Semaphore::MAX_PERMITS)))),

// poll_frame, replacing `pool.acquire`:
let permit = ready!(this.permits.poll_acquire(cx)).expect("the body never closes its semaphore");
let chunk = Chunk { buf: Vec::with_capacity(this.buffer_size), _permit: permit };
```

### 5.3 Rules

1. **Clamp the count** to `Semaphore::MAX_PERMITS` (`usize::MAX >> 3`): `Semaphore::new` panics above it. `unbounded_buffer_count_reserves_nothing` covers this.
2. **`worker::produce` takes `buffer_size` as an argument** and passes it to `fill_chunk`, instead of reading it from the lease. The job and reply channels and `Filled` carry `Chunk`.
3. **`JsonBody::spawn(value, count, size, expected_total, workers)` and `detached(value, count, size, expected_total)` create the semaphore.** No caller can pass one in, so two bodies cannot share. `BodySerializer::new_pool` is deleted; the one-shot functions pass `DEFAULT_BUFFER_COUNT` and `DEFAULT_BUFFER_SIZE`.
4. **Test access, `#[cfg(test)]` only:**
   - `JsonBody::permits(&self) -> Arc<Semaphore>`, returning `self.permits.clone_inner()`. Tests take it before dropping the body.
   - `Chunk::for_test(permits: &Arc<Semaphore>, size: usize) -> Chunk`, which takes a permit with `Arc::clone(permits).try_acquire_owned().expect(..)` (it consumes an `Arc`) and allocates `Vec::with_capacity(size)`. Used by the producer tests in `worker.rs`, which have no body.
5. **No waker code of our own.** When `poll_acquire` returns `Pending`, `poll_frame` returns `Pending`; nothing falls back to allocating. Under an exhausted cooperative budget, Tokio wakes the task again at once, which is harmless.
6. Frames stay `Bytes::from_owner(chunk)`. `JsonBody` stays `Send + Sync + Unpin` with its compile-time assertion (`PollSemaphore` is `Sync`). No `unsafe`.
7. `BodySerializer` holds `buffer_count`, `buffer_size` and `workers`. `JsonBody`'s `Debug` drops `body_id`.

### 5.4 Tests

- **Delete:** `pool.rs` with its test `panicking_waker_does_not_strand_the_others`, and `woken_waiter_dropped_without_repoll`. Both test the waiter queue, which is gone.
- **Port, in `src/stream/tests.rs`:** every `BufferPool::lazy(n, size)` followed by `detached(value, pool, ..)` becomes `detached(value, n, size, ..)`. Three tests shared one pool between two bodies: `assert_json`, `drop_body_before_bytes_and_poll_after_end` and `panic_returns_buffer_to_pool`. Their second body now gets its own count and size. Two kinds of check showed that a buffer came back: the second body finishing on the shared pool, and `pool.acquire(..)` in `producer_dropped_early_stops_and_returns_the_buffer`. Both become: take `permits()` from the first body before dropping it, and assert `available_permits() == n` once its frames are dropped.
- **Port, in `src/stream/worker.rs`:** replace `BufferPool::lazy(n, size)` with an `Arc::new(Semaphore::new(n))`, `acquire(&pool)` with `Chunk::for_test(&permits, size)`, and `assert_pool_intact(&pool, n)` with `assert_eq!(permits.available_permits(), n)`. Every `produce(..)` call passes the buffer size as its new argument (rule 2).
- **Port, in `src/stream/fuzz.rs`:** `check` creates the body with `detached(value, buffer_count, buffer_size, ..)`; `drive` no longer takes a pool.
- **Add** `waiting_body_dropped_with_frames_held`, run under Miri: a detached body of `"x".repeat(32)` with a count of 1 and a size of 8, so the output needs several frames. Take one frame and hold it. Poll the body with a `Waker` made from a test-owned `Arc<W>`, where `W` implements `std::task::Wake`: it is `Pending`. Take `permits()`. Drop that `Waker`, the body and the producer, then the frame. Then `available_permits()` is 1, `Arc::strong_count(&w)` is 1 (the semaphore released its clone of the waker), and nothing panicked.
- **S3 changes no file under `midiserde/tests/` and nothing in the harness.** If one needs a change, behavior changed: stop and report.

### 5.5 Done when

- The gate and the extra checks (§7.1) pass.
- The isolation and ceiling tests (§7.2) pass unchanged, and `each_body_is_limited_to_buffer_count` and `stalled_upload_does_not_block_another` pass 20 runs in a row alone, using the loop in §4.3.
- `grep -rnE "BufferPool|ChunkLease|WakeRest|deregister|body_id|initial_cap|alloc_body_id" midiserde/src` finds nothing.
- The tests and harness are as S2 left them. This prints nothing:

  ```sh
  find midiserde/tests midiserde/examples -type f -not -name .DS_Store | sort | xargs shasum | diff target/s2-tests.sha -
  ```

Then **stop and report** (§8). S4 waits for the maintainer.

## 6. S4: Simplify the Tests

Planned **after S3 is accepted**. In the S3 report, list the concrete changes below with their line counts, and wait for approval.

**Rule:** no behavior loses coverage. These all stay tested: byte-exact output for every fragment kind and adapter; one-byte and tiny frames; deep nesting; chunked and sized framing over real HTTP, as a client and a server body; all three length-mismatch modes; panics before and during streaming; drop of the value on the worker, including when the body is dropped early; `!Send` iterators; the per-body limit, wake on frame drop, and isolation; a large `buffer_count`; the flat-heap slow consumer; recursive types and the `Send` compile error.

**Candidates:**

1. **One `block_on`** with a timeout, in `tests/support/`. There are three: `tests/stream.rs`, `tests/stream_slow_consumer.rs`, and the `Park` loop in `tests/stream_fuzz.rs`.
2. **One HTTP/1.1 reader** in `tests/support/`. `tests/stream.rs` has `Reader`. The slow consumer has a stack-only `Window` because its heap is measured; keep it separate if sharing would allocate inside the measured window, and say which.
3. **One fuzz driver.** `src/stream/fuzz.rs` (hand-polled, tiny buffers) and `tests/stream_fuzz.rs` (real workers) share the shape of `drive` and `check`. Share them through `#[path]`, as the generator already is, with the polling strategy as a parameter.
4. **Fold overlapping tests:** the three length-mismatch tests (`sized_length_mismatch_modes` in `src/stream/tests.rs`, hand-polled; the test of the same name in `tests/stream.rs`, real workers; `sized_http_mismatch_modes`, over HTTP). In the S3 report, list which mode each one checks at which level, and propose which to keep. No other test is a candidate for folding.

*Done when:* the gate and extra checks pass, and test lines are reported before and after.

## 7. Gate, Test Names and Commits

### 7.1 Commands

**Gate**, for every milestone:

```sh
cargo fmt --all --check
cargo test --all-features
cargo clippy --all-features --all-targets -- -D warnings
cargo clippy -p midiserde --target wasm32-unknown-unknown --features full -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p midiserde --all-features --no-deps
cargo +nightly miri test -p midiserde --features stream --lib stream::
MIRIFLAGS="-Zmiri-tree-borrows" cargo +nightly miri test -p midiserde --features stream --lib stream::
```

At S0, the last two lines say `reqwest` in both places.

**Extra checks**, at S1 to S4:

```sh
ARBTEST_BUDGET_MS=2000 cargo test -p midiserde --all-features --test stream_fuzz
ARBTEST_BUDGET_MS=2000 cargo test -p midiserde --all-features --lib stream::fuzz
cargo test -p midiserde --all-features --test stream_slow_consumer -- --nocapture
cargo deny --all-features check licenses bans sources
```

The buffer spec's one allowed deviation still applies: if only the slow-consumer **heap threshold** assertions fail, record the values and the summary line, report them and continue. Do not edit thresholds or disable the test. Its length and digest checks must pass.

### 7.2 Named tests

All in `tests/stream.rs`, module `enabled`:

| Group | Tests |
|---|---|
| Isolation | `held_frame_does_not_stall_another_body`, `many_stalled_bodies_do_not_delay_others`, `two_bodies_each_get_their_own_buffers` |
| Ceiling | `each_body_is_limited_to_buffer_count`, `unbounded_buffer_count_reserves_nothing` |
| Stalled upload | `stalled_upload_does_not_block_another` |

### 7.3 Commits

S0 makes no commit. S1 to S4 are one commit each, made only if the maintainer has asked for commits. Give every copy or checkout you compare its own Cargo target directory.

## 8. What to Observe and Report

No figure passes or fails the work.

| Measure | S0 | S1 | S2 | S3 | S4 |
|---|---|---|---|---|---|
| Library code size | ✓ | ✓ | ✓ | ✓ | ✓ |
| Test code size | ✓ | | | ✓ | ✓ |
| Dependencies | ✓ | ✓ | | | |
| Memory per body (from the `small` run) | ✓ | | | ✓ | |
| Throughput | ✓ | | | ✓ | |
| Slow consumer | ✓ | | | ✓ | |

- **Library code size:** non-blank, non-comment lines before the first top-level `#[cfg(test)]` module, per file in the module.
- **Test code size:** all lines per file in the module's test files (`tests.rs`, `fuzz.rs`, and the `tests` modules of `worker.rs` and `ser.rs`) and in `tests/stream*.rs` and `tests/support/stream_fuzz_gen.rs`.
- **Dependencies:** `cargo tree -p midiserde --features <feature> -e normal --prefix none | sort -u | wc -l`.
- **Memory per body:** the harness's `small` run already counts heap allocations and bytes requested per body, for whole bodies from one `BodySerializer`. Report those two figures from the throughput runs. No separate measurement.
- **Throughput:** every harness run, five times each, release, `STREAM_WORKERS` unset, on the same idle machine: median, range and change. Large bodies now allocate once per chunk, so watch `single` and `equal`. A change within the baseline's spread is **inconclusive**.
- **Slow consumer:** the summary line, the margins to each threshold, and any threshold crossed.
- **For S3:** whether the code is simpler in your judgment, not only shorter.
- Anything that behaved differently from this document.

Do not change defaults, add caching or change the exchange protocol to improve a number.

## 9. What This Replaces

| Document and section | Change |
|---|---|
| Base spec: the reqwest API, `RequestBuilderExt`, §6.6 `Content-Type` | Gone. The crate returns a plain `http_body::Body` (§1). |
| Base spec §6.2 counters; buffer spec §3.4 | No counters (§4). |
| Base spec §7.2, §7.4; buffer spec §3.1 pool | A semaphore per body, no reuse (§5). |
| Buffer spec §6.2 ceiling tests | Behavior-only tests (§4.2). |
| Buffer spec §3.5, the `reqwest` feature name | The feature is `stream`; `wasm32` stays unsupported. |
| Base spec's open issue: an old waker dropped under the pool lock | Closed by S3: no lock and no waker code of our own. |
