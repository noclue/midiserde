# Design: Blocking JSON Streaming for `ureq` and `tiny_http`

## 0. How to Read This Document

- **Starting point:** branch `topic/reqwest-thread-locked` at `e42c3dd`, plus the uncommitted value-contract docs in `stream/mod.rs`, `docs/src/stream.md` and `docs/src/stream_article.md`. **Commit those first.** This document cites them. The async `stream` feature (`designs/stream_serializer.md`, `designs/per_upload_buffers.md`, `designs/minimize_reqwest.md`) has not been released, so its module layout and names can still change.
- **Status:** a proposal. Nothing here is implemented. §12 lists claims that still need a test before code depends on them.
- **Sources:** the facts about the HTTP crates come from reading their source on 2026-12-06: ureq 3.6.0 with ureq-proto 0.7.2, tiny_http 0.12.0 with chunked_transfer 1.5.0. File and line references are to those versions.
- "Reader" means the new `JsonReader`. "Core" means the resumable serializer that is now `stream/ser.rs`.
- **Out of scope:** a reader that owns its value (§11.5) and a `to_writer` push API (§11.1).

## 1. Problem

`midiserde::stream` streams JSON into an `http_body::Body` for hyper, reqwest and axum. Most of its code exists because the body is polled on an async transport task:

- The value moves to a pinned worker thread, so `T: Send + 'static`, while the iterators that `Serialize` builds may be `!Send`.
- Chunks travel over two `mpsc` channels, with a semaphore limiting how many are alive.
- Each chunk is owned by a frame, so a consumer that holds frames stalls the body (see "What the body expects from its consumer" in the book).
- Thread-locals, tracing spans and `Drop` run on the worker, not the caller.

Many programs use blocking I/O instead. ureq is the common blocking HTTP client, and tiny_http a common small blocking server. Both take a request or response body as a `std::io::Read`. Today a midiserde user on those crates has to build the whole JSON string first.

## 2. Goals and Non-Goals

### Goals

1. **One type for client and server.** A `JsonReader` that implements `std::io::Read` works as a ureq request body and as a tiny_http response body. ureq and tiny_http only get thin convenience helpers.
2. **No threads, channels, `Send` or `'static`.** The reader borrows the value and serializes on the caller's thread when `read` is called.
3. **No output buffers of its own.** The reader writes straight into the buffer the caller passes to `read`. Its own state is the existing 32-byte spill and the stack of nesting layers.
4. **Exact length checking for sized bodies.** The value is assumed not to change while it is written and to serialize to the same bytes every time (§7.3). A sized reader that finds a different length returns an error instead of the bytes that would make a wrong body look complete.
5. **The JSON core moves into its own module.** The async and blocking integrations share it. `stream` keeps its behavior and tests. Its only API change is the shape of `StreamError::LengthMismatch` (§6.1).
6. **Feature gates.** `blocking` for the reader, and `ureq` and `tiny_http` for the helpers.

### Non-Goals

- Streaming deserialization of request or response bodies.
- A blocking adapter for the async `JsonBody`, and the reverse.
- HTTP framing owned by midiserde (§11.3).
- Changing the async design beyond moving the core and the `LengthMismatch` change.

## 3. Why Blocking Is Simpler

A blocking transport calls `read(&mut buf)` on the thread that owns the request, and nothing else happens on that thread until `read` returns. That removes every async difficulty:

| Async `stream` | Blocking reader |
|---|---|
| `T: Serialize + Send + 'static`, moved to a worker | `&T` borrowed, `T: Serialize` (§7.1) |
| Worker pool, pinned producer task, `LocalPoolHandle` | None. Serialization runs inside `read` |
| Two `mpsc` channels and a semaphore | None |
| `buffer_count × buffer_size` of chunks per body | None. Writes into the caller's `buf` |
| Frames own chunks, so a hoarding consumer stalls the body | `read` copies into the caller's buffer. Nothing is held, so nothing can be hoarded |
| `Serialize` and `Drop` on a worker thread: no caller thread-locals or span, stack-size caveat | On the caller's thread, like `json::to_string` |
| Panic in `Serialize` becomes `StreamError::SerializerStopped` | Panic unwinds through `read` to the caller |
| Backpressure through permits | Natural: the transport calls `read` only after it has written the previous bytes |

The core already supports this. `SerializerState<'a>` borrows `&'a dyn Serialize`, is resumable at any byte (the existing tests stream with 1-byte chunks), and has no `Send` requirement. The hard part of the async design, a value owned by the thing that serializes it, does not arise when the reader borrows. Both crates call `read` synchronously inside `send` / `respond`, so a borrow lives long enough (§4).

## 4. What the Two Crates Accept

### 4.1 ureq 3.6.0

- `SendBody::from_reader(reader: &'a mut dyn Read) -> SendBody<'a>` (`send_body.rs:33`). **No `Send`, no `'static`.** A borrowed reader on the stack works, because `send` is synchronous.
- `AsSendBody` is sealed (`pub trait AsSendBody: Private`, `send_body.rs:257`), so midiserde cannot implement it. The helpers go through `SendBody::from_reader`.
- **Framing.** A reader body has no size, so ureq sends it chunked (`body_mode`, `send_body.rs:94-131`). If the request already has a `content-length` or `transfer-encoding` header, ureq uses that header instead (`has_send_body_mode`, `util.rs:368`, used at `run.rs:283`). A sized body is therefore the reader plus a `content-length` header. `RequestBuilder::headers_ref()` (`request.rs:130`) reads headers already set.
- **The send loop** (`run.rs:494-540`):
  - Sized: `body.read(output)` writes straight into ureq's output buffer, 128 KiB by default (`config.rs:1087`). There is no extra copy.
  - Chunked: ureq reads into a temporary buffer, then copies with chunk framing.
  - A body longer than `content-length` is rejected with `BodyLargerThanContentLength` (ureq-proto `client/sendbody.rs:51-58`).
  - A read error propagates with `?` and reaches the caller as `ureq::Error::Io` (`error.rs:31`). In chunked mode the terminating `0\r\n\r\n` is written only when a read returns `0`, so a failed body is never ended cleanly.
- **Stops reading once the length is reached.** In sized mode ureq calls `can_proceed()` and stops once the declared length has been sent. It does **not** call `read` again to see `Ok(0)`. A reader whose output is too long must therefore fail **before** handing over the last declared byte, not after (§7.3).
- **Redirects.** ureq never re-sends a request body: on 307/308 for a method with a body it does not follow the redirect (ureq-proto `client/redirect.rs:15-16`, `52-53`). `handle_redirect` then returns `Error::RedirectFailed` (`run.rs:604-620`), so the caller gets that error, not the redirect response. A non-replayable reader is therefore never read twice, and the helpers need no redirect handling.
- **MSRV:** ureq 3.6 declares Rust 1.85.

### 4.2 tiny_http 0.12.0

- `Request::respond<R: Read>(self, Response<R>)` (`request.rs:432`). **No `Send`, no `'static`.** `respond` is synchronous and writes the whole response before it returns, so a borrowed reader works.
- `respond` swallows `BrokenPipe`, `ConnectionAborted`, `ConnectionRefused` and `ConnectionReset` (`request.rs:461-468`). Other errors, including `InvalidData` from our reader, are returned.
- `Response::new(status, headers, data: R, data_length: Option<usize>, additional_headers)` (`response.rs:196`). `R: Read` only. `StatusCode` implements `From<u16>` (`common.rs:102`).
- `ResponseBox = Response<Box<dyn Read + Send>>` (`response.rs:49`), and `Response::boxed` needs `R: Send + 'static`. **A `JsonReader` cannot be boxed this way**, because the core holds `Box<dyn Seq>`, which may be `!Send` (§9.4).
- **Choosing the framing** (`choose_transfer_encoding`, `response.rs:118-183`), in this order:
  1. HTTP/1.0 → always identity (`response.rs:124-126`).
  2. Status 1xx or 204 → identity.
  3. **A `TE` request header naming an encoding the server supports wins** (`response.rs:135-160`). A client sending `TE: chunked` gets a chunked response even when the response has a length. The response cannot override this.
  4. No length, **or a length at or above `chunked_threshold`, which defaults to 32,768 bytes** → chunked. So `data_length: Some(len)` alone does not produce a `Content-Length` header for any body of 32 KiB or more. Call `with_chunked_threshold(usize::MAX)` to get one.
  5. Otherwise identity with `Content-Length`.
- **HTTP/1.0 without a length: tiny_http buffers the whole response** with `read_to_end` before sending (`response.rs:378-390`). That is exactly the memory spike streaming is meant to avoid. A sized reader avoids it.
- **Identity bodies are copied until end of file, not until `Content-Length`.** The body is sent with `io::copy(&mut reader, &mut writer)` (`response.rs:440-447`). tiny_http does not stop at `data_length`. A reader that produces too many bytes corrupts the connection, and one that produces too few leaves the client waiting. The reader must check the length itself.
- **The chunked encoder writes the end marker when it is dropped.** `chunked_transfer::Encoder` writes `0\r\n\r\n` in `Drop` (`encoder.rs:159-166`), including while unwinding or after `io::copy` returns an error. **A chunked tiny_http response that fails partway reaches the client as a correctly ended chunked body with truncated JSON.** midiserde cannot prevent this without writing the HTTP framing itself (§11.3).
- **Body-less responses still drain the reader in one case.** tiny_http skips the body for `HEAD` (`request.rs:449`) and for statuses 1xx, 204 and 304 (`response.rs:392-398`). That decision comes **after** the `read_to_end` buffering above. So whenever identity framing has no length, the whole reader is serialized into memory and then thrown away: a `HEAD` over HTTP/1.0, or a 1xx or 204 status, which force identity framing on any version (step 2). With a length, or with chunked framing, the reader is dropped unread.
- Dropping a `Request` without responding sends an empty 500 (`request.rs:488-497`).
- The writer under the response is `BufWriter::with_capacity(1024, socket)` (`client.rs:63`). `io::copy` reads in pieces of std's copy buffer, about 8 KiB (§12, item 4). The cost of each `read` call matters more here than with ureq.
- `Request::http_version()` (`request.rs:271`) and `Request::method()` (`request.rs:253`) are public, so a helper can detect HTTP/1.0 and `HEAD`.
- **MSRV:** tiny_http 0.12 declares none.

### 4.3 Conclusion

Both crates take any `std::io::Read` with no `Send` or `'static` bound on their main path. **One `JsonReader` serves both client and server.** The integration features are not needed for correctness. They exist to set the right headers and to avoid the problems in §4.2 that are easy to miss.

## 5. Module Layout, Features and Dependencies

### 5.1 Layout

```text
midiserde/src/
  json_stream/            (private) the core, shared by both integrations
    mod.rs                serialized_len, LengthMismatch
    ser.rs                moved from stream/ser.rs, with its unit tests
  stream/                 async, unchanged apart from imports and LengthMismatch
    mod.rs body.rs worker.rs tests.rs fuzz.rs
  blocking/               new
    mod.rs                JsonReader, to_reader, to_sized_reader, re-exports
    ureq.rs               feature "ureq":      pub mod ureq
    tiny_http.rs          feature "tiny_http": pub mod tiny_http
    tests.rs
```

- `lib.rs`: `#[cfg(any(feature = "stream", feature = "blocking"))] mod json_stream;` and `#[cfg(feature = "blocking")] pub mod blocking;`. The `blocking` module has no `wasm32` `compile_error!`. `ureq` and `tiny_http` get one each, as `stream` has.
- **The modules `blocking::ureq` and `blocking::tiny_http` have the same names as the crates.** Inside `blocking/`, always write the crates as `::ureq::…` and `::tiny_http::…`. In `blocking/mod.rs` a bare `ureq::` would mean the child module. That keeps the public paths `midiserde::blocking::ureq::RequestBuilderExt` and `midiserde::blocking::tiny_http::respond_json`.
- Every new module gets `#![deny(unsafe_code)]`. The reader needs no `unsafe`. The only `unsafe` stays `step_stack` in the core.
- Inside `blocking/mod.rs`, gate `pub mod ureq` and `pub mod tiny_http` with `not(target_arch = "wasm32")` as well as their feature, as `lib.rs` does for `pub mod stream`, so `wasm32` builds see only the `compile_error!`. Add `#[cfg_attr(docsrs, doc(cfg(feature = "...")))]` to `blocking`, `blocking::ureq` and `blocking::tiny_http`.

### 5.2 `Cargo.toml`

```toml
[dependencies]
miniserde = "0.1"
itoa = { version = "1.0", optional = true }    # moved out of the non-wasm table
zmij = { version = "1.0", optional = true }    # moved out of the non-wasm table
# base64, chrono, jiff, time unchanged

[target.'cfg(not(target_arch = "wasm32"))'.dependencies]
bytes = { version = "1.10.1", optional = true }
http-body = { version = "1", optional = true }
tokio = { version = "1.51", default-features = false, features = ["rt", "sync"], optional = true }
tokio-util = { version = "0.7.20", default-features = false, features = ["rt"], optional = true }
ureq = { version = "3", default-features = false, optional = true }
tiny_http = { version = "0.12", default-features = false, optional = true }

[features]
stream    = ["dep:bytes", "dep:http-body", "dep:itoa", "dep:zmij", "dep:tokio", "dep:tokio-util"]
blocking  = ["dep:itoa", "dep:zmij"]
ureq      = ["blocking", "dep:ureq"]
tiny_http = ["blocking", "dep:tiny_http"]
full      = ["macros", "base64", "chrono", "jiff", "time", "blocking"]
```

- **`itoa` and `zmij` must move to the unconditional `[dependencies]` table.** Features cannot be target-specific, only dependencies can. With the current layout, `blocking` would enable nothing on `wasm32` and the core would not compile there. Both crates are pure Rust and build on `wasm32`.
- `blocking` joins `full`, which stays `wasm32`-safe. `ureq` and `tiny_http` stay out of `full`, because they need networking.
- Update the feature list in the `lib.rs` crate docs, the README feature table and the comment above `full`.
- `ureq` and `tiny_http` with `default-features = false` keep their TLS and other defaults out of midiserde. Users enable those in their own `Cargo.toml`.

### 5.3 MSRV

- `blocking`: find the lowest Rust version that passes `cargo +<version> check -p midiserde --no-default-features --features blocking`, and record it in the README feature table like the other features. Nothing in the design needs more than the core already uses.
- `ureq`: Rust 1.85, ureq's own minimum.
- `tiny_http`: measure it the same way as `blocking`.

### 5.4 Versions

ureq 3 and tiny_http 0.12 types appear in the helper signatures. A new major of either needs a new midiserde feature (`ureq4`) or a breaking midiserde release. The helpers are kept small so this stays cheap (§11.4).

## 6. The Core Refactor (M1)

### 6.1 Move and the shared error

- `stream/ser.rs` moves to `json_stream/ser.rs`, with its `#[cfg(test)] mod tests`. The `#[allow(unsafe_code)]` on `step_stack` moves with it, and `json_stream/mod.rs` gets `#![deny(unsafe_code)]`.
- `serialized_len`: the `pub(crate)` function in `ser.rs` stays there. The public wrapper moves from `stream/mod.rs` to `json_stream/mod.rs` and is re-exported as `stream::serialized_len` and `blocking::serialized_len`.
- `LengthMismatch` becomes a struct in `json_stream/mod.rs`:

  ```rust
  #[derive(Debug, Clone, PartialEq, Eq)]
  pub struct LengthMismatch {
      /// Byte count from the `serialized_len` pass.
      pub expected: u64,
      /// Bytes produced when the mismatch was found. Below `expected`: the
      /// output was short, and this is its full length. Above `expected`: the
      /// output was long, and this is a lower bound.
      pub actual: u64,
  }

  impl LengthMismatch {
      pub fn is_too_long(&self) -> bool { self.actual > self.expected }
  }

  impl std::error::Error for LengthMismatch {}
  ```

  It is not `#[non_exhaustive]`, so tests and users can build it. The cost is that adding a field later is a breaking change. Its `Display`:
  - too short: `JSON stream length mismatch: expected {expected} bytes, produced {actual}; the value must not change while its body is written and must serialize to the same bytes every time`
  - too long: the same, but `produced at least {actual}`.

  Re-export it as `stream::LengthMismatch` and `blocking::LengthMismatch`. Both paths name the same type.
- **`actual` is always different from `expected`.** When a too-long output is found exactly at the boundary, both integrations set `actual = expected + 1`. That is valid because an unfinished state always has at least one more byte to produce (§6.3). Without this, the message would read "expected 100 bytes, produced 100". Today the async body has this flaw in two tests, and both change from `actual == 4` to `actual == 5`: the `(4, false)` case in `sized_length_mismatch_modes`, and `length_mismatch_releases_the_value`. The rule: every too-long mismatch that today reports `actual == expected` reports `expected + 1`. The too-short case of `sized_length_mismatch_modes` (expected 7, actual 4) does not change.
- `StreamError::LengthMismatch { expected, actual }` becomes `StreamError::LengthMismatch(LengthMismatch)`. Its `Display` forwards to the struct. The message keeps the prefix `JSON stream length mismatch`, which `tests/stream.rs` checks. Update the pattern matches in `stream/tests.rs` (`sized_length_mismatch_modes`, `length_mismatch_releases_the_value`) to the tuple-variant shape. **This is the only change to the `stream` API.**

### 6.2 A slice output

Today the only real output is `fill_chunk(&mut Vec<u8>, limit)`, which writes into a `Vec`'s capacity through `ChunkSink`. The reader needs to write into `&mut [u8]`. Generalize `ChunkSink` over where the bytes go, and keep `Sink` as the one trait the state machine talks to:

```rust
/// Where `ChunkSink` puts bytes. Two impls, no unsafe.
trait Out {
    fn room(&self) -> usize;
    fn put(&mut self, bytes: &[u8]);       // requires bytes.len() <= room()
}
struct VecOut<'a> { out: &'a mut Vec<u8>, limit: usize }   // today's behavior
struct SliceOut<'a> { buf: &'a mut [u8], len: usize }      // len = bytes written so far

/// Implements `Sink` exactly as today's `ChunkSink`, over any `Out`.
struct ChunkSink<'a, O: Out> { out: O, spill: &'a mut Spill }

impl SerializerState<'_> {
    /// Drain the spill, drive, then the StepStack-with-empty-stack → Done step.
    /// That final step is what `fill_chunk` does today, and it lives only here.
    fn fill<O: Out>(&mut self, out: O) -> O;
    pub(crate) fn fill_chunk(&mut self, out: &mut Vec<u8>, limit: usize);  // calls fill(VecOut)
    pub(crate) fn fill_slice(&mut self, buf: &mut [u8]) -> usize;          // calls fill(SliceOut)
}
```

- `write_small` keeps its spill logic. **`write_unescaped` must respect `room()`.** `emit_str` already scans only `sink.remaining()` bytes, so this holds today. Keep the `debug_assert`.
- `CountingSink` and the test-only `StringSink` stay as they are.
- Gate `VecOut` and `fill_chunk` with `#[cfg(any(feature = "stream", test))]`, and `SliceOut` and `fill_slice` with `#[cfg(any(feature = "blocking", test))]`, so a build with only one of the features has no dead-code warnings.
- Writing into `Vec::spare_capacity_mut` would avoid `Out` but needs `unsafe` to set the length, so it is rejected.

### 6.3 The invariant the reader relies on

**`fill_slice` returns `0` for a non-empty `buf` only when the value is finished. An unfinished state always has at least one more byte to produce.** `drive` loops `while !sink.is_full()`. The steps that emit nothing (`Init`, and `StepStack` choosing the next element) always lead to a step that emits something, or to `Done`. The final `StepStack` → `Done` step in `fill` runs after every fill, including one that only drained the spill. A test checks this for every buffer size from 1 to 64 over the arbtest generators in `tests/support/stream_fuzz_gen.rs` (§10).

## 7. `JsonReader` (M2)

### 7.1 API

```rust
/// Streams the JSON for a borrowed value through `std::io::Read`.
pub struct JsonReader<'a> {
    state: SerializerState<'a>,
    expected: Option<u64>,   // Some for sized readers
    emitted: u64,
    status: Status,
}

enum Status {
    Streaming,
    Finished,                  // every later read: Ok(0)
    Failed(LengthMismatch),    // every later read: Err(InvalidData, the same LengthMismatch)
    Poisoned,                  // set before drive, cleared after; still set means a panic
}

impl<'a> JsonReader<'a> {
    pub fn new<T: Serialize>(value: &'a T) -> Self;     // chunked: no length
    pub fn sized<T: Serialize>(value: &'a T) -> Self;   // walks once for the length
    /// Total length of a sized reader. Never changes, whatever has been read.
    pub fn content_length(&self) -> Option<u64>;
}

impl Read for JsonReader<'_> { /* §7.2, §7.3 */ }
impl fmt::Debug for JsonReader<'_> { /* expected, emitted, status; not the value */ }

pub fn to_reader<T: Serialize>(value: &T) -> JsonReader<'_>;
pub fn to_sized_reader<T: Serialize>(value: &T) -> JsonReader<'_>;
pub use crate::json_stream::{serialized_len, LengthMismatch};
```

- **No `?Sized` on anything that returns a reader** (`new`, `sized`, `to_reader`, `to_sized_reader`, `json_response`). The reader holds `&'a dyn Serialize` in `Phase::Init`, and `&'a T` only coerces to that when `T: Sized`. The `&value` trick that `serialized_len` uses borrows a local, so it cannot be returned with `'a`. The alternatives were rejected:
  - calling `value.begin()` in the constructor would walk the value eagerly: it allocates the first layer, breaks the zero-walk `HEAD` rule in §9.2, and moves panics in `begin()` from `read` into the constructor;
  - boxing the value would add an allocation;
  - a generic `JsonReader<'a, T: ?Sized = dyn Serialize>` would add a type parameter everywhere for no gain.

  Nothing is lost. miniserde implements `Serialize` for `&T` with `T: ?Sized`, so a caller holding `s: &str`, a slice or `&dyn Serialize` writes `to_reader(&s)`. Functions that finish within the call (`serialized_len`, `send_json_stream`, `send_json_stream_sized`, `respond_json`) keep `?Sized`, using a local `&value` as `serialized_len` does today.
- It has no builder and no settings. The buffer size is whatever the caller passes to `read`.
- `content_length`, not `len`, so it is clear that it is the total, and so clippy's `len_without_is_empty` does not fire.
- **`sized` runs the value's `Serialize` inside the constructor.** A panic in the length pass leaves `sized` (or `to_sized_reader`, or the sized helpers) before anything is sent. Document this.
- `JsonReader` is neither `Send` nor `UnwindSafe`. It holds `&dyn Serialize` and boxed iterators that may be neither. Document this, and do not add `unsafe impl`s.

### 7.2 `Read` contract

- **`status` is checked first.** `Failed` and `Poisoned` return `Err` for every call, including `read(&mut [])`. `Finished` returns `Ok(0)`.
- In `Streaming`, `read(&mut [])` returns `Ok(0)` and changes nothing, as `Read` allows.
- Otherwise `read` returns `Ok(n)` with `n >= 1` until the JSON ends. The call that writes the last byte returns `Ok(n)` and sets `Finished` (the state knows it is finished right after that fill, §6.3). Every later call returns `Ok(0)`.
- It never returns `ErrorKind::Interrupted` or `WouldBlock`.
- `Failed`: every later call returns `Err(InvalidData)` wrapping the same `LengthMismatch`. `io::Error` is not `Clone`, so the error is rebuilt from the stored struct on each call.
- **Poisoning is required, not optional.** `drive` takes the phase out with `mem::replace(&mut self.phase, Phase::Done)` before it calls user code (`ser.rs:290`). If `Serialize` panics, the state is left at `Done`, and an unpoisoned reader would return `Ok(0)` on the next call: a clean end of file and a silently truncated body. So `read` sets `status = Poisoned` before `fill_slice` and restores it afterwards. This is plain assignment, not a `Drop` guard: if the panic unwinds, the restore never runs. A `Poisoned` reader returns `Err(ErrorKind::Other, "JSON serializer panicked earlier; the body is incomplete")` on every later call.

### 7.3 The value contract and sized readers

Both integrations make the same two assumptions. They are documented as a contract (book chapter, "The value must not change while it is written"):

1. **The value does not change while the body is written.** A stream walks the value for as long as the transfer lasts, so a value with interior mutability that another thread changes can produce JSON that mixes two states. Nothing can detect that. The documentation tells callers to stream an immutable snapshot. The borrowed reader helps: while the `&T` is held, Rust forbids changes except through interior mutability.
2. **Serializing the value again produces the same bytes.** A sized reader walks it once for the length and once to stream it.

Breaking either is a bug in the caller, but it is **reported as an error, not a panic**, as in the async body. One bad value then fails one transfer, not the process. The error goes through paths ureq and tiny_http are built for, while a panic would unwind through their internals and, with `panic = "abort"`, end the whole server.

A sized reader counts `emitted` and limits each fill to `expected - emitted` (`&mut buf[..(buf.len() as u64).min(remaining) as usize]`. Converting `remaining` to `usize` first would truncate on 32-bit targets). **The bytes that complete the declared length are only released if the JSON also ends there.**

| Case after a fill | What `read` does |
|---|---|
| `emitted` reaches `expected` and the value is finished | `Ok(n)`, status `Finished` |
| `emitted` reaches `expected` but the value is **not** finished (too long) | `Err(InvalidData, LengthMismatch { expected, actual: expected + 1 })` **instead of** those bytes, status `Failed`. The caller never receives exactly `expected` bytes, so neither ureq (which stops reading at the length, §4.1) nor the peer sees a correctly framed, truncated JSON |
| The value finishes with `emitted + n < expected`, where `n` is this fill (too short) | `Err(InvalidData, LengthMismatch { expected, actual: emitted + n })` instead of the final bytes and instead of an early `Ok(0)`, status `Failed`. `actual` counts the held-back fill, so it is the full length of the short output |
| Neither | `Ok(n)` |

This is stricter than the async body, which checks a whole chunk at a time. Withholding the last fill costs nothing: the bytes are already in the caller's buffer, and `Err` tells the caller to ignore them. Callers get the struct back with `err.get_ref().and_then(|e| e.downcast_ref::<LengthMismatch>())`.

### 7.4 Memory

The reader itself allocates nothing. Its state is the existing `SerializerState`: a 32-byte spill and the `Vec` of layers. The value's own `Serialize` still allocates one `Box<dyn Seq>` or `Box<dyn Map>` per nesting level while it is read. The output buffer belongs to the transport: 128 KiB in ureq, std's copy buffer plus a 1 KiB `BufWriter` in tiny_http.

## 8. `ureq` Helpers (M3, feature `ureq`)

```rust
pub trait RequestBuilderExt {
    /// Chunked JSON body.
    fn send_json_stream<T: Serialize + ?Sized>(self, value: &T)
        -> Result<::ureq::http::Response<::ureq::Body>, ::ureq::Error>;
    /// Sized JSON body with `Content-Length` from one length pass.
    fn send_json_stream_sized<T: Serialize + ?Sized>(self, value: &T)
        -> Result<::ureq::http::Response<::ureq::Body>, ::ureq::Error>;
}

impl RequestBuilderExt for ::ureq::RequestBuilder<::ureq::typestate::WithBody> { /* ... */ }
```

**The helpers own the framing.** They do not interpret framing headers the caller has already set. ureq decides whether framing is already set with its own parser: the first value only, no trimming (`util.rs:377-391`), and a case-sensitive `contains("chunked")` for `transfer-encoding`. ureq-proto then frames the body with a different parser that trims spaces and tabs (`parse_content_length_value`, `body.rs:580-592`). Any rule of ours that accepts a caller's value can disagree with one of them. For example, `content-length: "42 "` matches after trimming, but ureq does not see it as a length and adds `Transfer-Encoding: chunked` beside it, which ureq-proto then rejects as conflicting. So the presence of either header is an error, whatever its value:

| Header already on the builder | `send_json_stream` (chunked) | `send_json_stream_sized` |
|---|---|---|
| `content-type` absent | set `application/json` | set `application/json` |
| `content-type` present | keep it | keep it |
| `content-length` present, any value | **error** | **error** |
| `transfer-encoding` present, any value | **error** | **error** |

A caller who needs their own framing uses the manual recipe below.

**Steps.**
1. `headers_ref()`. If it is `None`, the builder already holds an error: call `send` with the reader at once, without the length pass, so ureq reports its own error.
2. Check the table above. The checks only test whether a header exists (`contains_key`), so an invalid request never walks the value.
3. Chunked: `JsonReader::new(value)`. Sized: `JsonReader::sized(value)`, then set `content-length` from `reader.content_length()`. **That is the only length pass.** Do not call `serialized_len` as well, or the value is walked twice before streaming.
4. `self.send(SendBody::from_reader(&mut reader))`.

Each **error** is returned before anything is sent, as `::ureq::Error::Io(io::Error::new(ErrorKind::InvalidInput, "…"))`. ureq has no user-error variant. The message names the header.

- A length change reaches the caller as `::ureq::Error::Io` with `InvalidData` (§7.3), and the inner error downcasts to `LengthMismatch`.
- `send_json_stream_sized` runs the length pass before connecting. A panic there leaves the call before any I/O.
- 307/308 redirects need no handling in the helpers. ureq does not follow them for requests with a body, so the reader is never read twice. The caller gets `::ureq::Error::RedirectFailed`, not the redirect response (§4.1).
- Without the feature, the same works by hand, and the docs show it:

```rust
let mut body = midiserde::blocking::to_reader(&value);
agent.post(url)
    .header("content-type", "application/json")
    .send(ureq::SendBody::from_reader(&mut body))?;
```

## 9. `tiny_http` Helpers (M3, feature `tiny_http`)

### 9.1 API

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Framing { Chunked, Sized }

/// A 200 response with `Content-Type: application/json` and the framing from §9.2.
/// Add headers or change the status with tiny_http's `with_header` / `with_status_code`,
/// then pass it to `request.respond`.
pub fn json_response<'v, T: Serialize>(
    request: &::tiny_http::Request,
    value: &'v T,
    framing: Framing,
) -> std::io::Result<::tiny_http::Response<JsonReader<'v>>>;

/// `json_response` with `status`, then `request.respond(..)`.
pub fn respond_json<T: Serialize + ?Sized>(
    request: ::tiny_http::Request,
    status: impl Into<::tiny_http::StatusCode>,
    value: &T,
    framing: Framing,
) -> std::io::Result<()>;
```

- `json_response` borrows the request only to read its version and method. The returned response borrows only the value, so the caller can then move the request into `respond`.
- **`respond_json` with status 1xx, 204 or 304** sends `Response::empty(status)`, with no `Content-Type` header, and never walks the value, as tiny_http itself would drop the body (§4.2). It does not pass the reader to tiny_http, which for 1xx and 204 would serialize the whole value into memory first.
- **`json_response` cannot do this,** because the caller sets the status after it returns. Its docs say: for 1xx, 204 and 304 use `Response::empty` instead, because tiny_http would buffer the whole JSON for 1xx and 204 and then discard it.
- If `respond_json` returns an error before responding, for example the 32-bit `InvalidInput` in §9.2, the `Request` is dropped and tiny_http sends an empty 500 (§4.2). Callers must not try to respond a second time.
- **There is no default framing.** The caller chooses it each time, and the docs explain the trade-off (§9.3). Chunked avoids the second walk. Sized lets the client detect a failure.
- Sized responses set `data_length` **and `with_chunked_threshold(usize::MAX)`**. Without the threshold override, any body of 32 KiB or more goes out chunked and the length is never sent (§4.2).
- The `Err` cases are listed in §9.2.

### 9.2 Framing rules

The rows apply in this order. The first that matches wins.

| Request or status | `Framing::Chunked` | `Framing::Sized` |
|---|---|---|
| Status 1xx, 204 or 304 (`respond_json` only) | Empty body. The value is never walked | Empty body. The value is never walked |
| HTTP/1.0 or older (`*request.http_version() <= HTTPVersion(1, 0)`, the same test tiny_http uses), any method including `HEAD` | **Switches to sized.** Unsized identity framing makes tiny_http buffer the whole body, even for `HEAD` (§4.2) | Sized |
| HTTP/1.1 `HEAD` | Chunked headers, and the value is never walked | Sized headers. The value is walked once for the length and never streamed |
| HTTP/1.1, `GET` and others | `JsonReader::new`, `data_length: None` | `JsonReader::sized`, `data_length: Some(len)`, threshold `usize::MAX` |

Two notes modify the result of the table. They are not rows and do not take part in the ordering:

- **A sized result whose length is `usize::MAX` or more** (only possible on 32-bit targets, because `data_length` is a `usize`). It includes `usize::MAX` itself, because tiny_http compares `length >= chunked_threshold` (`response.rs:173`), so even the raised threshold would send that length chunked. HTTP/1.1: use `data_length: None` with the reader still sized, so the length check still runs, though tiny_http frames the response as chunked. HTTP/1.0: return `Err(InvalidInput)`, because tiny_http would buffer the whole body. This also covers an HTTP/1.0 request that switched from `Framing::Chunked` to sized.
- **tiny_http may still send a sized response chunked** if the client sent `TE: chunked` (§4.2, step 3). The helper does not detect or work around this. The reader stays sized, so a length change is still an error, but the end marker is written (§9.3).

### 9.3 Failure visibility

| Failure | Chunked | Sized, identity framing |
|---|---|---|
| `Serialize` panics | Unwinds through tiny_http. **`Encoder::drop` writes `0\r\n\r\n`**, so the client sees a correctly ended body with truncated JSON | Unwinds. There is no end marker. The body is shorter than `Content-Length`, so the client sees an incomplete transfer |
| Second pass has a different length | Not checked | `read` returns `InvalidData` before the last bytes (§7.3), and `respond` returns it (§4.2). The body is shorter than `Content-Length` |

Truncated JSON is invalid unless the document is a single number, so a JSON parser on the client usually notices anyway. HTTP still reports success in the chunked case, however. **The docs recommend `Framing::Sized` from tiny_http when the client must be able to tell a failure from success.** The guarantee has one exception: a client that sends `TE: chunked` forces chunked framing (§9.2). What the client sees after a failed sized response also depends on whether tiny_http keeps the connection open (§12, item 3).

### 9.4 `ResponseBox`

Handlers that return `ResponseBox` cannot box a `JsonReader`, because it is `!Send` (§4.2). They change their shape instead: take the `Request` and call `respond_json`, or build with `json_response` and call `respond`. A reader that owns its value would not help here: it would be `!Send` too (§11.5).

Making the reader `Send` would require `Serialize` impls to build only `Send` iterators. That throws away the property this whole design gets from blocking I/O, so it is rejected.

## 10. Tests

All commands are collected in a new `scripts/check.sh`. The repository has no CI, and `deploy.sh` runs no cargo commands. The script runs:

- `cargo test --workspace --all-features`
- `cargo check -p midiserde --no-default-features --features blocking`, and the same for `ureq` and for `tiny_http`, so each feature builds alone. This is `check`, not `test`: most integration tests (`basic.rs`, `flatten.rs` and others) use the derive macros without a feature gate and do not compile without `macros`.
- `cargo test -p midiserde --features blocking,macros,base64`, and the same with `ureq` and with `tiny_http` in place of `blocking`, so each feature is tested without `stream`.
- `cargo check -p midiserde --target wasm32-unknown-unknown --no-default-features --features blocking`
- `cargo +nightly miri test -p midiserde --features stream,blocking,macros,base64 --lib -- stream:: blocking::`. The `stream::` filter also matches `json_stream::`, because test filters match substrings.
- `cargo clippy --workspace --all-features --all-targets -- -D warnings`. The tree passes this at `e42c3dd`, so findings are new.

**Gating.** Every new test binary in `midiserde/tests/` starts with an inner `#![cfg(all(...))]` naming every feature it uses, as `stream_fuzz.rs` and `stream_slow_consumer.rs` do. A round trip between ureq and tiny_http needs `ureq`, `tiny_http` and `macros`. Adding the hyper test server or reqwest also needs `stream`. In `blocking/tests.rs`, the tests that use `tests/support/stream_fuzz_gen.rs` are gated with `#[cfg(all(feature = "macros", feature = "base64"))]`, because the generators use the derive and `with::base64`.

**Core (M1).** All existing tests pass. The changes are the imports, the `LengthMismatch` tuple-variant shape, and the two too-long-at-the-boundary assertions now expecting `actual == 5` (§6.1). `ser.rs`'s unit tests move with it. `stream/tests.rs`, `stream/fuzz.rs` and the `worker.rs` tests stay, because they exercise `JsonBody`. The Miri test for self-borrowing nested iterators runs on the moved code.

**Reader (M2).** In `blocking/tests.rs`:
- Output matches `miniserde::json::to_string` for read sizes 1 to 64, 8 KiB and 128 KiB, over the generators in `tests/support/stream_fuzz_gen.rs`.
- `Ok(0)` only at the end (§6.3). `read(&mut [])` returns `Ok(0)` and does not advance the reader. After `Ok(0)`, every later `read` returns `Ok(0)`.
- Sized: the `Flip` value from the async tests (§7.3), in both directions, at read sizes 1, 2, 3, 4, 7 and 64. Check that:
  - the call that would complete `expected` returns `Err(InvalidData)` whose inner error is the expected `LengthMismatch`, including `actual == expected + 1` for the too-long case;
  - no `Ok` call ever brings the total to `expected` while the value is unfinished;
  - every later call returns an equal `LengthMismatch`.
- `content_length()` stays the same before, during and after reading.
- A panic in `Serialize` during `read` propagates, and every later `read` returns the poison error, not `Ok(0)`.
- A panic in the length pass leaves `JsonReader::sized`.
- The value is borrowed. A trybuild compile-fail test shows that `JsonReader` cannot outlive it. It goes in `tests/compiletest.rs`, gated `#[cfg(feature = "blocking")]`, with fixtures in `tests/blocking_compile/`, next to `stream_compile`. It must not go in `blocking/tests.rs`, because Miri would then run trybuild.
- Miri runs a small set, since `fill_slice` reaches the `unsafe` in `step_stack`: nested self-borrowing iterators at read size 1, the `Flip` cases, and poisoning. The generator sweep over read sizes is `#[cfg_attr(miri, ignore)]`, as `stream/fuzz.rs` does today.

**Integrations (M3).** First move these into `tests/support/`, so other test binaries can use them:
- the counting `#[global_allocator]` from `tests/stream_slow_consumer.rs`, with its peak-tracking helpers. A global allocator can only be declared in the binary that uses it, so the support module provides the type and each binary declares the static;
- a new hyper test server that accepts `POST` and reads the request body. `tests/stream.rs` has a raw-TCP reader (`serve_one`) and a `GET`-only hyper server inside a test (`hyper_server_streams_an_axum_body`). Neither fits, so this is a new helper, not a move.

Then, in-process round trips over `127.0.0.1`:
- ureq client → tiny_http server, both using midiserde, with both framings. One test exercises both helpers.
- ureq client → the hyper test server, and reqwest client → tiny_http server, so neither side is only tested against midiserde.
- ureq header table (§8): every error row fails before sending and before any walk, measured with a `Serialize` that counts `begin()` calls. Every keep or set row produces the expected headers on the server. The sized helper walks the value exactly twice: once for the length and once to stream it.
- ureq redirect: a server answering a `POST` with 307 makes `send_json_stream` return `Error::RedirectFailed`, and the reader is never read again.
- tiny_http, HTTP/1.0: a raw `TcpStream` client sends `GET / HTTP/1.0` for a 1 MiB body with `Framing::Chunked`. Check:
  - the response has `Content-Length` and no `Transfer-Encoding`;
  - **peak live heap during the response stays below 256 KiB above the baseline**. The client reads into a fixed stack buffer and discards the bytes, so it does not add to the counter. Without the switch to sized, tiny_http's `read_to_end` would add about 1 MiB.
- tiny_http: a 100 KiB `Framing::Sized` response carries `Content-Length`, which proves the threshold override.
- tiny_http, `HEAD` over HTTP/1.1: headers only. A `Serialize` that counts `begin()` calls shows zero walks for chunked and one for sized.
- tiny_http, `HEAD` over HTTP/1.0 with `Framing::Chunked`: exactly one walk (the length pass), and peak heap below the same 256 KiB threshold for a 1 MiB value.
- tiny_http, `respond_json` with 204 and with 304, both framings: an empty body and zero walks.
- tiny_http, a client sending `TE: chunked` to a sized response: the response is chunked (this documents §9.2), and a length change still makes `respond` return `InvalidData`.
- Length change end to end: ureq's `send` returns `Io` with `InvalidData`, tiny_http's `respond` returns the error, and its client sees a body shorter than `Content-Length`.

**Performance (observed, not gated).** Throughput of `JsonReader` with 1 KiB, 8 KiB and 128 KiB reads against `json::to_string`, using the existing `stream_throughput` shapes. This shows the per-`read` overhead that tiny_http's small reads expose (§4.2).

## 11. Alternatives Considered

### 11.1 A push API instead of `Read`

`to_writer(&value, impl Write)` is simpler: a loop around `fill_slice` with a stack buffer. Neither ureq nor tiny_http takes a writer for a body, though. tiny_http's `into_writer` gives the raw socket with no HTTP framing. **Out of scope.** It can be added later for files and pipes without changing anything here.

### 11.2 Running the async `JsonBody` with `block_on`

This drags the worker pool, Tokio and `Send + 'static` into blocking code, which is everything this design removes. Rejected.

### 11.3 Writing tiny_http's framing ourselves

`Request::into_writer` would let midiserde write the status line, headers and chunked framing, and leave out the end marker on failure. That fixes the chunked failure in §9.3, and the `TE: chunked` exception. It also means reimplementing `Date`, `Server`, keep-alive, `HEAD` and `Expect` handling, and keeping them correct as tiny_http changes. Rejected in favor of recommending `Framing::Sized`. Revisit if users need chunked responses that fail visibly.

### 11.4 No integration features, only documentation

Since any `Read` works, the features could be replaced by documentation recipes. The recipes are short, but each has a problem that is easy to miss: the `chunked_threshold` override, the HTTP/1.0 buffering, and `Content-Length` with ureq. Two small features with tests are the better trade. If either crate's major-version churn becomes a burden, fall back to recipes.

### 11.5 A reader that owns its value

An `OwnedJsonReader` would let a function return a body or response built from data it created itself, and would fit `ureq::SendBody::from_owned_reader`. It is a self-referential struct. The only option without hand-written `unsafe` is the `self_cell` crate, whose macro expands to `unsafe` code.

**Out of scope until a user needs it.** The borrowed reader covers both crates' main paths. The cases it does not cover are solved by changing the code's shape: respond inside the function that owns the value (`respond_json`), return the value instead of the body, or keep shared data in application state or behind an `Arc` and borrow it where the body is sent. It would also not help with `ResponseBox`, which needs `Send` (§9.4). If it is ever added, it is purely additive.

## 12. To Verify Before Depending On It

1. **ureq with a short body.** If a reader returns `Ok(0)` before the declared `content-length`, the ureq send loop (`run.rs:500-537`) does not seem to stop on `SendBody::ended`, and may spin. Our sized reader never does this (§7.3), and the helpers refuse any caller-set `content-length` or `transfer-encoding` (§8). A hand-built `SendBody::from_reader` with a wrong length might. Test it, and report upstream if it spins. *Result:* 3.6.0 spins; 3.6.1 returns an error ("request body is shorter than content-length").
2. **ureq after an error or panic in `read`.** Whether the connection is dropped and not returned to the pool. It must not be reused.
3. **tiny_http after an error in `respond`.** Whether the connection is closed or kept alive. After a short sized body it must not serve the next request on the same socket.
4. **Read sizes.** The `read` sizes tiny_http actually uses on the identity and the chunked path. std's `io::copy` buffer size, and its special case for a `BufWriter` destination, decide this.

Settled since the first draft: ureq's redirect behavior (§4.1), tiny_http's choice of transfer encoding including HTTP/1.0 and `TE` (§4.2), and which errors `respond` swallows (§4.2).

## 13. Milestones

| | Work | Done when |
|---|---|---|
| M0 | Commit the value-contract docs (§0) | — |
| M1 | Move the core to `json_stream/`. Add `Out`, `fill` and `fill_slice`. Make `LengthMismatch` a struct with `actual > expected` for too long. Move `itoa` and `zmij` to `[dependencies]` | All existing tests pass with the changes listed in §10, and so does Miri. The `stream` API changes only in `StreamError::LengthMismatch`'s shape |
| M2 | `blocking` feature: `JsonReader`, `to_reader`, `to_sized_reader`, re-exports. `scripts/check.sh` | §10 reader tests pass. The `wasm32` check passes. MSRV is recorded |
| M3 | `ureq` and `tiny_http` features. Examples `blocking_ureq` and `blocking_tiny_http` in the `midiserde_examples` crate, next to `stream_axum` and `stream_reqwest`: add `ureq` and `tiny_http` to its `[dev-dependencies]` and `blocking`, `ureq`, `tiny_http` to its `midiserde` features. That crate enables features through dev-dependencies, so no `required-features` entry is needed. Shared test support | §10 integration tests pass. §12 items 1 to 4 are answered |
| M4 | Book chapter "Blocking streaming", rustdoc, README feature table, changelog | Covers the value contract, the failure table in §9.3, the `TE: chunked` exception, the `ResponseBox` limitation, and a "tiny_http behaviours to know" list for users who skip the helpers: the 32 KiB `chunked_threshold`; `read_to_end` buffering for HTTP/1.0, `HEAD` over HTTP/1.0, and 1xx or 204 without a length; `io::copy` not stopping at `Content-Length`; the end marker written on drop; the 500 sent when a `Request` is dropped |

M1 is useful on its own and can land with the async review. M2 does not depend on M3.
