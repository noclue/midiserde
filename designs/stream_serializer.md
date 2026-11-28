# Specification: Streaming JSON `reqwest::Body` (Fixed Pool + `Bytes::from_owner`)

## 1. Overview & Goals

Build a pull-driven, asynchronous JSON serializer in `midiserde::reqwest` that streams serializable Rust types directly into a `reqwest::Body` (`http_body::Body`) using a **bounded pool of reusable byte buffers** (default: **2 × 32 KiB = 64 KiB**):

- **Bounded output buffering**: Serializing a 50 MiB+ JSON payload never allocates an output `String`/`Vec<u8>` proportional to total payload size. Output buffer memory is capped at `buffer_count × buffer_size` (plus at most `buffer_count` tiny `Bytes::from_owner` wrapper allocations in flight at once).
- **Explicit traversal-allocation model**: While output buffering is strictly bounded, traversal still performs whatever allocations the underlying `miniserde::Serialize` implementations perform—namely one small `Box<dyn Seq>` / `Box<dyn Map>` per **active nesting level** on the serializer stack (freed as each container closes), any `Cow::Owned(String)` materialized by an adapter for a single field (e.g. `midiserde::with::base64` allocates ~1.33× that field's byte slice, whereas `String` / `&str` fields borrow via `Cow::Borrowed` with zero extra allocation), and any container returned by a `#[mini(with = "...")]` adapter (collected per-field via `sanitize_fragment`; see §3.1).
- **Zero buffer reallocation**: Individual `Vec<u8>` pool buffers are pre-allocated with `Vec::with_capacity(buffer_size)` and filled strictly up to `buffer_size` bytes via bounded `extend_from_slice` slices (`len + n <= buffer_size <= capacity`, so `Vec` never reallocates)—even for multi-megabyte strings, escape sequences, or numbers straddling chunk boundaries.
- **Sound, safe public API & SemVer compatibility**: Thread safety across async `.await` points is enforced at compile time via an `unsafe trait SendSerialize` marker (auto-implemented by `#[derive(midiserde::Serialize)]` using HRTB bounds that never break structs containing non-`SendSerialize` fields), encapsulating the minimal internal `unsafe` blocks (`extend_lifetime!`, `ValueBox`'s single `NonNull`/`Box::from_raw` root borrow, and `Send` on `BodyInner`) behind a safe public API, with an explicit `unsafe` escape hatch `AssertSend<T>` for foreign `miniserde::Serialize`-only types.
- **Ergonomic `reqwest` integration**: One-call `to_body` / `to_sized_body`, fluent `RequestBuilder` extension methods, and a pre-allocatable, clone-shareable `BodySerializer` with configurable buffer count and size.

---

## 2. Dependencies, Platform Gates & Module Layout

### `midiserde/Cargo.toml`

`midiserde` depends on `reqwest` with `default-features = false` so it never forces a TLS backend (`rustls`/`native-tls`) or HTTP/2 onto downstream applications; applications enable TLS, `http2`, etc. on their own `reqwest` dependency via Cargo feature unification.

On non-Wasm targets (`cfg(not(all(target_arch = "wasm32", any(target_os = "unknown", target_os = "none"))))`, matching `reqwest`'s own `if_hyper!` gate), `reqwest::Body::wrap` and `http-body` are used for true streaming bodies. On `wasm32`, `reqwest`'s browser `Body` lacks `Body::wrap` and `http-body`, so `bytes`, `http-body`, and `sync_wrapper` are target-gated; `BodySerializer` becomes a zero-cost config stub (`__pending_count()` returning `0`), and `to_body` / `to_sized_body` / `RequestBuilderExt` fall back to `reqwest::Body::from(ser::to_string(&value))` (buffered with `Content-Length`) so `--all-features` builds remain green on WebAssembly.

```toml
[package]
# `#[diagnostic::on_unimplemented]` stabilized in Rust 1.78 (note: enabling the
# optional `reqwest` feature pulls `reqwest 0.13`, which itself requires Rust 1.85+).
rust-version = "1.78"

[dependencies]
itoa = { version = "1.0", optional = true }
reqwest = { version = "0.13", default-features = false, optional = true }
zmij = { version = "1.0", optional = true } # Same 1.x major as miniserde for byte-identical float output

[target.'cfg(not(all(target_arch = "wasm32", any(target_os = "unknown", target_os = "none"))))'.dependencies]
bytes = { version = "1.10.1", optional = true }     # Includes #773 from_owner+to_vec leak fix & #801 vtable drop
http-body = { version = "1", optional = true }
sync_wrapper = { version = "1.0", optional = true }

[features]
reqwest = [
    "dep:reqwest",
    "dep:bytes",
    "dep:http-body",
    "dep:sync_wrapper",
    "dep:itoa",
    "dep:zmij",
]
```

Dev-dependencies (all `MIT` / `Apache-2.0`, compliant with `deny.toml`):

```toml
[dev-dependencies]
arbitrary = { version = "1", features = ["derive"] }
arbtest = "0.3"
socket2 = "0.6"
tokio = { version = "1", features = ["rt", "macros", "net", "io-util", "time", "sync"] }
```

### File Structure

- `midiserde/src/lib.rs` (unconditional, zero extra deps) — `SendSerialize` unsafe marker trait (`#[diagnostic::on_unimplemented]` + impls for `core`/`std`/`miniserde::json::Value` types), `Shared<P>`, `AssertSend<T>`, and `#[doc(hidden)] pub mod __private` (`sanitize_fragment` helper for `#[mini(with = "...")]`).
- `derive/src/ser.rs` — Non-breaking HRTB `unsafe impl SendSerialize` emission on `#[derive(midiserde::Serialize)]` structs and enums, plus `sanitize_fragment` wrapping for `#[mini(with = "...")]` fields.
- `midiserde/src/reqwest/`:
  - `mod.rs` — Public API: `DEFAULT_BUFFER_COUNT`, `DEFAULT_BUFFER_SIZE`, `StreamError`, `serialized_len`, `to_body`, `to_sized_body`, `BodySerializer`, `BodySerializerBuilder`, `RequestBuilderExt`, and re-exports of `JsonBody` (non-wasm), `SendSerialize`, `Shared`, `AssertSend`.
  - `pool.rs` (non-wasm) — `BufferPool`, `ChunkLease` (`AsRef<[u8]>` + panic-safe `Drop`), `VecDeque` waiter queue, `Bytes::from_owner` handoff.
  - `ser.rs` — Unified `SerializerCore` + `Sink` emitter (`ChunkSink` with 32-byte spillover, zero-buffer `CountingSink` for `serialized_len`, and `pub(crate)` `StringSink` / `ser::to_string` for unit tests and `wasm32` fallback).
  - `body.rs` (non-wasm) — `JsonBody<T>` (`Unpin`, `Debug`, `Send`, `Sync`) implementing `http_body::Body<Data = Bytes, Error = StreamError>`.

---

## 3. Public API Specification

### 3.1 Crate-Root Traits & Adapters (`midiserde`)

Defined unconditionally in `midiserde` so data-model crates without the `reqwest` feature enabled still implement `SendSerialize` and can use `Shared` with `json::to_string` / `to_value`:

```rust
/// Marker trait for `miniserde::Serialize` types whose serialization state is
/// safe to send across threads when `Self: Sync`.
///
/// # Safety
/// When `Self: Sync`:
/// 1. Calling `miniserde::Serialize::begin(&self)` and (if `Self: SerializeMapBuilder`)
///    `SerializeMapBuilder::create_ser_map(&self)` must never store `!Send` state
///    (such as `Rc` or `MutexGuard`) inside any returned `Fragment::Seq` or
///    `Fragment::Map` / `Box<dyn Map>`.
/// 2. Any `Cow::Borrowed` string in `Fragment::Str` or map keys must borrow from
///    `self` or `'static` memory (never thread-local storage).
/// 3. Every nested `&dyn miniserde::Serialize` yielded by any reachable `Seq` or
///    `Map` iterator must refer to `Sync` data (so `&dyn Serialize` is `Send`)
///    and must itself uphold `SendSerialize`'s contract.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not proven safe to stream across threads (`midiserde::SendSerialize`)",
    label = "`{Self}` does not implement `midiserde::SendSerialize`",
    note = "derive `midiserde::Serialize` (ensuring all serialized fields implement `SendSerialize`), wrap `Arc<T>` in `midiserde::Shared(...)`, or—after verifying `Serialize::begin` and `create_ser_map` hold no `!Send` state or TLS borrows—wrap in `unsafe {{ midiserde::AssertSend::new(...) }}`"
)]
pub unsafe trait SendSerialize: miniserde::Serialize {}

/// Deref-forwarding wrapper (e.g. `Shared(Arc::new(value))`) because `miniserde`
/// implements `Serialize` for `&T` and `Box<T>` but not `Arc<T>` or `Rc<T>`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Shared<P>(pub P);

impl<P: std::ops::Deref> miniserde::Serialize for Shared<P>
where
    P::Target: miniserde::Serialize,
{ /* delegates `begin()` to `(**self).begin()` */ }

impl<P: std::ops::Deref> SerializeMapBuilder for Shared<P>
where
    P::Target: SerializeMapBuilder,
{ /* delegates `create_ser_map()` to `(**self).create_ser_map()` for #[mini(flatten)] */ }

unsafe impl<P: std::ops::Deref> SendSerialize for Shared<P>
where
    P::Target: SendSerialize + Sync,
{}

/// Escape hatch for foreign types that only implement upstream `miniserde::Serialize`
/// (which does not emit `SendSerialize`).
///
/// Intentionally does NOT implement `Default`, which would bypass `unsafe fn new`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AssertSend<T>(T);

impl<T> AssertSend<T> {
    /// # Safety
    /// Caller guarantees `T` upholds [`SendSerialize`]'s full contract (including
    /// `SerializeMapBuilder::create_ser_map` if `T` is used with `#[mini(flatten)]`).
    pub const unsafe fn new(value: T) -> Self { Self(value) }
    pub fn into_inner(self) -> T { self.0 }
}
// Also implements Deref, DerefMut, miniserde::Serialize, SerializeMapBuilder,
// and `unsafe impl<T: miniserde::Serialize> SendSerialize for AssertSend<T> {}`.
```

**`SendSerialize` implementations & SemVer-safe derive rules**:
- **Standard & `miniserde` types**: Implemented in `midiserde` for `()`, `bool`, `u8..=u64`, `usize`, `i8..=i64`, `isize`, `f32`, `f64`, `str`, `String`, `&T` (`T: ?Sized + SendSerialize + Sync`), `Box<T>` (`T: ?Sized + SendSerialize + Sync`), `Cow<'_, T>` (`T: ?Sized + ToOwned + SendSerialize + Sync`), `Option<T>`, `[T]`, `[T; N]`, `Vec<T>`, `(A, B)`, `HashMap<K, V, H>`, `BTreeMap<K, V>`, and `miniserde::json::{Value, Number, Array, Object}` (bounded on inner element/value types implementing `SendSerialize + Sync`, and `K: Sync` for map keys).
- **Derived enums**: Unconditionally emit `unsafe impl midiserde::SendSerialize for #ident {}` (variants only emit `Fragment::Str(Cow::Borrowed("..."))`). Enums do **not** implement `SendFlatten`: a user can add a safe `SerializeMapBuilder` that captures `!Send` state, so flattening an enum requires a manual `unsafe impl SendFlatten`.
- **`SendFlatten`**: unsafe marker, supertraits `SerializeMapBuilder + SendSerialize`. Flattened fields are bounded on `SendFlatten`, not `SendSerialize`. Implemented for `#[mini(stream)]` structs, `HashMap` / `BTreeMap`, `Shared`, `AssertSend`, and for `&T` / `Box<T>` by delegation (those blanket `SerializeMapBuilder` impls block a safe user impl on the reference or the box).
- **Derived structs (`#[mini(stream)]`, HRTB, `Self` erased)**:
  - The `SendSerialize` / `SendFlatten` impls are opt-in via `#[mini(stream)]` on the struct. Without it, no streaming impl is emitted, so direct, mutual, and generic recursion compile and `json::to_string` is unchanged.
  - Bounding a concrete field type directly (`where FieldTy: SendSerialize`) is a hard compile error (`E0277` trivial bound) on stable Rust when `FieldTy` lacks `SendSerialize`, which would break existing crates containing non-`SendSerialize` fields even when `reqwest` is disabled.
  - Occurrences of the struct being derived (`Node` or `Self` inside `Node`) are rewritten to a local witness `__MidiSendOk` before the bound is emitted. `Vec<Node>` becomes `Vec<__MidiSendOk>: SendSerialize`, which does not mention `Node`, so direct and generic recursion do not overflow. Mutually recursive structs still overflow if **both** carry `#[mini(stream)]`; stream those with a manual `unsafe impl SendSerialize`.
  - Instead, `derive/src/ser.rs` emits, only under `#[mini(stream)]`:
    ```rust
    #[allow(private_bounds)]
    unsafe impl #impl_generics midiserde::SendSerialize for #ident #ty_generics
    where
        #(#existing_where_predicates,)*
        for<'__s> Self: miniserde::Serialize,
        #(for<'__s> #rewritten_field_tys: #field_marker + ::core::marker::Sync,)*
    {}
    unsafe impl #impl_generics midiserde::SendFlatten for #ident #ty_generics /* same where clause */ {}
    ```
    `#field_marker` is `SendFlatten` for `#[mini(flatten)]` fields and `SendSerialize` otherwise. `#rewritten_field_tys` includes **only** fields that are neither `#[mini(skip_serializing)]` nor a non-flatten `#[mini(with = "...")]`, with `Self` erased (so generic parameters used only in `PhantomData<T>` or skipped fields do not block `SendSerialize`, private field types do not trigger `private_bounds` warnings, and structs with non-`SendSerialize` fields still compile cleanly while simply not implementing `SendSerialize`).
- **`#[mini(with = "...")]` fields via stateless `midiserde::__private::sanitize_fragment`**:
  - The generated `__With_<field>` wrapper struct keeps its existing zero-overhead shape (`struct __With<'a>(&'a Struct);`—no extra fields on `__Map` and no `OnceLock`).
  - `__With_<field>::begin(&self)` simply returns `midiserde::__private::sanitize_fragment(#with_path::serialize(&self.0.#field))`:
    - **`Null | Bool | Str | U64 | I64 | F64`**: Returned unchanged (`0` allocations, `0` overhead on `json::to_string`). Note: a custom `with` module returning `Cow::Borrowed` must borrow from the field argument or `'static`, never a thread-local.
    - **`Seq(mut seq)` or `Map(mut map)`**: Because `miniserde::ser::Seq::next(&mut self)` and `Map::next(&mut self)` borrow `self` (the iterator itself) rather than the outer struct, `sanitize_fragment` drains the adapter's iterator synchronously on the calling thread into an internal `OwnedValue` tree (`OwnedValue::Seq(Vec<OwnedValue>)` or **order- and duplicate-key-preserving** `OwnedValue::Map(Vec<(String, OwnedValue)>)`—intentionally *not* `miniserde::json::Object`/`BTreeMap`, which would sort keys and alter `json::to_string` output), drops the adapter's original iterator before `begin()` returns, and returns `Fragment::Seq(Box::new(OwnedSeq { items, idx: 0 }))` or `Fragment::Map(Box::new(OwnedMap { entries, idx: 0 }))` handing out references into its own `Vec` (`OwnedValue` implements `miniserde::Serialize` via slice iterators).
  - **Documented trade-off**: Any `#[mini(with = "...")]` field that returns `Fragment::Seq` or `Fragment::Map` (such as `with::time::duration`'s 2-element `[secs, nanos]`) is eagerly collected for that single field on both `json::to_string` and streaming paths.

### 3.2 `midiserde::reqwest` Module API

```rust
pub use crate::{AssertSend, SendSerialize, Shared};

pub const DEFAULT_BUFFER_COUNT: usize = 2;
pub const DEFAULT_BUFFER_SIZE: usize = 32 * 1024; // 32 KiB

/// Error emitted if a `to_sized_body` / `json_stream_sized` payload produces a
/// different number of bytes during streaming than its upfront `serialized_len` pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamError { /* expected vs actual byte count; implements Display + std::error::Error */ }

/// Compute the exact UTF-8 byte length that `value` will serialize to,
/// allocating zero output buffers (O(depth) traversal stack only).
pub fn serialized_len<T: ?Sized + miniserde::Serialize>(value: &T) -> u64;

/// 1. Super-simple one-function streaming `reqwest::Body` (up to 2 × 32 KiB buffers,
/// allocated lazily on demand so payloads <= 32 KiB only allocate 1 buffer).
///
/// Takes `value` by owned `'static` value (pass `Shared(Arc::new(value))` to share).
/// Uses `Transfer-Encoding: chunked` on HTTP/1.1.
pub fn to_body<T>(value: T) -> ::reqwest::Body
where
    T: SendSerialize + Send + Sync + 'static;

/// Like [`to_body`], but runs a synchronous [`serialized_len`] pre-pass on the calling
/// thread before returning so `Body::size_hint().exact()` is set upfront and `reqwest`/`hyper`
/// sends `Content-Length` instead of `Transfer-Encoding: chunked`.
///
/// Caveats: traverses `&value` twice (`skip_serializing_if` and `with::serialize` run twice,
/// so e.g. `with::base64` encodes twice; wrap construction in `tokio::task::spawn_blocking`
/// if pre-scanning tens of MiB on a latency-sensitive executor). If `T` is nondeterministic
/// across passes, streaming aborts with [`StreamError`] instead of silently truncating JSON.
pub fn to_sized_body<T>(value: T) -> ::reqwest::Body
where
    T: SendSerialize + Send + Sync + 'static;

/// 2. Pre-allocated, configurable, reusable serializer pool.
///
/// Cloning `BodySerializer` shares the underlying pre-allocated buffer pool (`Arc`),
/// allowing a single pool to be reused across sequential requests (zero buffer
/// allocations after construction) or shared across concurrent requests with a hard
/// combined buffer ceiling.
#[derive(Clone, Debug)]
pub struct BodySerializer { /* Arc<BufferPool> on non-wasm; unit stub on wasm32 */ }

impl Default for BodySerializer {
    /// Eagerly pre-allocates `DEFAULT_BUFFER_COUNT` (2) buffers of `DEFAULT_BUFFER_SIZE` (32 KiB).
    fn default() -> Self;
}

impl BodySerializer {
    /// Eagerly pre-allocates `DEFAULT_BUFFER_COUNT × DEFAULT_BUFFER_SIZE` immediately.
    pub fn new() -> Self;

    /// Configure custom buffer count and buffer size.
    pub fn builder() -> BodySerializerBuilder;

    /// Wrap `value` into a streaming `reqwest::Body` backed by this pool.
    pub fn to_body<T>(&self, value: T) -> ::reqwest::Body
    where
        T: SendSerialize + Send + Sync + 'static;

    /// Like [`Self::to_body`], with an upfront [`serialized_len`] pass for `Content-Length`.
    pub fn to_sized_body<T>(&self, value: T) -> ::reqwest::Body
    where
        T: SendSerialize + Send + Sync + 'static;

    /// Lower-level constructor returning the concrete `http_body::Body` implementation.
    #[cfg(not(all(target_arch = "wasm32", any(target_os = "unknown", target_os = "none"))))]
    pub fn to_http_body<T>(&self, value: T) -> JsonBody<T>
    where
        T: SendSerialize + Send + Sync + 'static;

    /// Like [`Self::to_http_body`], with exact `size_hint()` and runtime length verification.
    #[cfg(not(all(target_arch = "wasm32", any(target_os = "unknown", target_os = "none"))))]
    pub fn to_sized_http_body<T>(&self, value: T) -> JsonBody<T>
    where
        T: SendSerialize + Send + Sync + 'static;

    /// Observability hook for integration tests (number of times `acquire` returned `Pending`; `0` on wasm).
    #[doc(hidden)]
    pub fn __pending_count(&self) -> usize;
}

#[derive(Clone, Copy, Debug)]
pub struct BodySerializerBuilder {
    buffer_count: usize,
    buffer_size: usize,
}

impl BodySerializerBuilder {
    /// Number of buffers in the pool (default: 2). Panics in `build()` if 0.
    pub fn buffer_count(self, count: usize) -> Self;

    /// Capacity in bytes of each buffer (default: 32 KiB). Panics in `build()` if 0.
    ///
    /// Note: each `poll_frame` fills up to one `buffer_size` chunk synchronously before
    /// yielding back to the executor; `16 KiB..=256 KiB` is recommended so individual
    /// polls do not stall cooperative async tasks.
    pub fn buffer_size(self, bytes: usize) -> Self;

    /// Immediately allocates `buffer_count` buffers of `buffer_size` bytes on the heap (non-wasm).
    pub fn build(self) -> BodySerializer;
}

/// 3. Ergonomic extension on `reqwest::RequestBuilder`.
pub trait RequestBuilderExt: Sized {
    fn json_stream<T>(self, value: T) -> Self
    where
        T: SendSerialize + Send + Sync + 'static;

    fn json_stream_sized<T>(self, value: T) -> Self
    where
        T: SendSerialize + Send + Sync + 'static;

    fn json_stream_with<T>(self, value: T, serializer: &BodySerializer) -> Self
    where
        T: SendSerialize + Send + Sync + 'static;

    fn json_stream_sized_with<T>(self, value: T, serializer: &BodySerializer) -> Self
    where
        T: SendSerialize + Send + Sync + 'static;
}

impl RequestBuilderExt for ::reqwest::RequestBuilder { /* ... */ }
```

### 3.3 `RequestBuilderExt` Semantics & Streaming Caveats

1. **Exact header & error preservation algorithm (works identically on native and `wasm32`)**:
   - First reset any prior body to an empty cloneable slice: `let builder = self.body(::reqwest::Body::default());` (`Body::default()` is zero-alloc static empty `Bytes`; on an `Err` `RequestBuilder` this is a no-op, and on an `Ok` builder with a previous streaming body it makes `try_clone()` succeed).
   - Probe with `builder.try_clone()`:
     - **`None`**: `builder` holds a prior builder error (e.g. invalid URL or header). Drop `value` without constructing the body (skipping `serialized_len` too on `*_sized`) and return `builder` so `.send().await` surfaces the original `reqwest::Error`.
     - **`Some(_)`**: `builder` is guaranteed `Ok(Request)`. Construct `body`, call `let (client, Ok(mut req)) = builder.build_split() else { unreachable!() };`, remove `CONTENT_LENGTH` and `TRANSFER_ENCODING` (they describe the previous body), then set `Content-Type: application/json` unless every existing value is already a JSON media type (`application/json`, or a subtype ending in `+json`, parameters included). `multipart/form-data` and `application/x-www-form-urlencoded` are replaced. Set `*req.body_mut() = Some(body)`, and return `::reqwest::RequestBuilder::from_parts(client, req)`.
2. **Documented streaming body behavior**:
   - **Non-cloneable (non-wasm)**: `reqwest::Body::wrap` produces a single-pass stream, so `RequestBuilder::try_clone()` returns `None` after attaching the body, `307`/`308` redirects cannot replay the body, and `reqwest::retry` policies will not retry it.
   - **Framing**: On non-wasm HTTP/1.1, unsized `to_body` / `json_stream` uses `Transfer-Encoding: chunked` (and `DATA` frames on HTTP/2 when downstream enables `reqwest/http2`). For servers requiring `Content-Length` (e.g. S3 pre-signed PUTs or strict gateways), use `to_sized_body` / `json_stream_sized`. (`HashMap` iteration order is deterministic across the two passes as long as the map is not mutated.)

---

## 4. Internal Architecture

```mermaid
sequenceDiagram
    participant H as hyper / reqwest
    participant B as JsonBody<T>
    participant P as BufferPool (2 × 32 KiB)
    participant L as ChunkLease (Bytes::from_owner)

    H->>B: poll_frame(Pin<&mut Self>, cx)
    alt self.done == true
        B-->>H: Poll::Ready(None)
    else self.done == false
        B->>P: acquire(body_id, cx.waker())
        alt Free or lazy-allocatable Vec<u8> available
            P-->>B: Some(ChunkLease { buf, initial_cap, pool })
            B->>B: fill_chunk(&mut lease.buf, buffer_size)
            alt Sized length mismatch detected
                B-->>H: Poll::Ready(Some(Err(StreamError)))
            else Valid chunk
                B->>L: Bytes::from_owner(lease)
                B-->>H: Poll::Ready(Some(Ok(Frame::data(bytes))))
                Note over H,L: Socket write completes, hyper drops Bytes
                L->>P: Drop: buf.clear(), push free Vec<u8>, drain waiters
                L->>H: wake all drained waiters (outside Mutex lock)
            end
        else All buffers in flight on socket
            P-->>B: None (waker registered in VecDeque)
            B-->>H: Poll::Pending
        end
    end
```

### 4.1 Fixed Buffer Pool & Panic-Safe `ChunkLease` (`pool.rs`)

```rust
struct BufferPool {
    buffer_size: usize,
    state: Mutex<PoolState>,
    next_body_id: AtomicU64,
    pending_count: AtomicUsize,
}

struct PoolState {
    free: Vec<(Vec<u8>, usize)>,      // (buffer, initial_capacity); Vec pre-sized to buffer_count
    unallocated: usize,               // 0 for eager BodySerializer; DEFAULT_BUFFER_COUNT for lazy to_body
    waiters: VecDeque<(u64, Waker)>,  // bounded by concurrent bodies sharing this pool
}
```

- **Acquisition (`acquire(self: &Arc<Self>, body_id: u64, waker: &Waker) -> Option<ChunkLease>`)**:
  - Locks `state` using `.unwrap_or_else(|e| e.into_inner())` (panic-immune on shared pools).
  - **Case 1 (`state.free.pop()` returns `Some((buf, initial_cap))`)**: Removes any queued waiter entry matching `body_id`, drops the lock, and returns `Some(ChunkLease { buf, initial_cap, pool: Arc::clone(self) })`.
  - **Case 2 (`state.free` is empty and `state.unallocated > 0`)**: Decrements `state.unallocated`, removes any waiter entry for `body_id`, **releases the `MutexGuard`**, and allocates `Vec::with_capacity(self.buffer_size)` outside the lock (no unwind rollback guard needed, as global allocator OOM aborts in Rust), then wraps `(buf, buf.capacity())` in `ChunkLease`.
  - **Case 3 (`state.free` is empty and `state.unallocated == 0`)**: Updates existing `(body_id, w)` in `state.waiters` via `w.clone_from(waker)` or `push_back((body_id, waker.clone()))`, increments `pending_count` (`Ordering::Relaxed`), and returns `None`.
  - **Panic-leak immunity**: Because `acquire` returns `ChunkLease` directly and `fill_chunk` writes into `&mut lease.buf`, any panic inside user `Serialize` code unwinds through `ChunkLease::drop`, returning the cleared buffer to `free`.
- **Recycling (`ChunkLease::drop`) & Deadlock-Free Wakeup**:
  - `ChunkLease` stores `buf: Vec<u8>`, `initial_cap: usize`, `pool: Arc<BufferPool>`, and implements `AsRef<[u8]>` (`&self.buf`).
  - In `Drop::drop(&mut self)`:
    1. `let mut buf = std::mem::take(&mut self.buf);` (zero `unsafe`, leaves empty 0-cap `Vec` in `self.buf`).
    2. `debug_assert_eq!(buf.capacity(), self.initial_cap);` and `buf.clear()`.
    3. Locks `pool.state` (`.unwrap_or_else(|e| e.into_inner())`), pushes `(buf, self.initial_cap)` onto `state.free`, pops the first waker via `let first = state.waiters.pop_front().map(|(_, w)| w);` (**zero heap allocations** in the 0/1-waiter case while preserving `state.waiters`'s `VecDeque` capacity), and if `!state.waiters.is_empty()` drains the rest into a temporary `Vec<Waker>` (`state.waiters.drain(..).map(|(_, w)| w).collect()`).
    4. **Drops the `MutexGuard` first**, then calls `wake()` on `first` and each remaining waker.
    - **Complexity & deadlock guarantee**: Waking all waiters on return prevents lost wakeups when a woken `JsonBody` is dropped before re-polling or blocked on an HTTP/2 per-stream flow-control window. With $W$ concurrent bodies sharing one pool, each chunk return wakes up to $W$ tasks ($O(W^2)$ wakeups across a burst), which is negligible at target pool concurrency and documented on `BodySerializer`.
- **Cancellation cleanup**: `JsonBody::drop` calls `pool.deregister(self.body_id)`, removing any entry for `body_id` from `state.waiters`.

### 4.2 Unified Resumable Serializer & Sink Emitter (`ser.rs`)

To guarantee `fill_chunk`, `serialized_len`, and `ser::to_string` can never diverge, `SerializerCore<'a>::drive` emits through a private monomorphized `Sink` trait (`ChunkSink` for bounded streaming chunks, `CountingSink(u64)` for zero-allocation `serialized_len`, and `StringSink(String)` for `pub(crate) fn to_string`), while keeping `Spill` alongside `SerializerCore<'a>` so `&mut self.spill` and `&mut self.core` split-borrow cleanly:

```rust
enum Layer<'a> {
    Seq { seq: Box<dyn Seq + 'a>, first: bool },
    Map { map: Box<dyn Map + 'a>, first: bool },
}

enum Phase<'a> {
    Init(&'a dyn Serialize), // Root shared borrow stored ONCE here and never recreated
    Fragment(Fragment<'a>),
    Str {
        s: Cow<'a, str>,
        pos: usize,          // byte offset in `s`; opening `"` has ALREADY been emitted
        after: AfterStr<'a>,
    },
    StepStack,
    Done,
}

enum AfterStr<'a> {
    Value,
    MapKey(&'a dyn Serialize),
}

struct Spill {
    buf: [u8; 32],
    pos: u8,
    len: u8,
}

pub(crate) struct SerializerCore<'a> {
    stack: Vec<Layer<'a>>,
    phase: Phase<'a>,
}

pub(crate) struct SerializerState<'a> {
    core: SerializerCore<'a>,
    spill: Spill,
}
```

#### Zero-Reallocation Copy & Single-Write Loop Invariant

Every atomic non-string emission is at most **24 bytes** (`zmij::Buffer` ≤ 24 B, `itoa::Buffer` ≤ 20 B, `\u00xx` = 6 B, `false`/`null`/`true` = 4–5 B, `":` / `,"` = 2 B, structural punctuation = 1 B).

- **100% safe bounded writes (`extend_within_limit`)**:
  `ChunkSink` writes via a tiny safe helper:
  ```rust
  debug_assert!(out.len() + bytes.len() <= limit && limit <= out.capacity());
  out.extend_from_slice(bytes);
  ```
  Because `out.len() + bytes.len() <= limit <= out.capacity()` always holds, `Vec::extend_from_slice` never calls `reserve` or reallocates, requiring **zero `unsafe`**. Temporary stack buffers from `itoa::Buffer::new().format(n)` and `zmij::Buffer::new().format_finite(n)` are copied synchronously into `out` / `spill.buf` before the temporary drops.
- **`fill_chunk(&mut self, out: &mut Vec<u8>, limit: usize)`**:
  1. **Drain spillover (no early return!)**: If `spill.pos < spill.len`, copy `n = min((spill.len - spill.pos) as usize, limit - out.len())` from `spill.buf[spill.pos as usize..]` into `out` via `extend_within_limit` and advance `spill.pos += n as u8`.
  2. **Drive core (`if out.len() < limit`)**: Only when room remains in `out`, construct `ChunkSink { out, limit, spill: &mut self.spill }` and call `self.core.drive(&mut sink)`.
     - Inside `drive`: loops `while !sink.is_full()` (`out.len() < limit`). At the start of every iteration, `spill.pos == spill.len` (`spill` is empty) and `out.len() < limit`. Calling `sink.write_small(bytes)` (`bytes.len() <= 24`) copies `n = min(bytes.len(), limit - out.len())` into `out` and any excess `bytes[n..]` into `spill.buf[0..rem]`; whenever excess is written, `out.len() == limit` (`sink.is_full() == true`), so the `while` loop **immediately exits**—making `spill` clobber or overflow impossible even at `buffer_size = 1`.
     - **State transitions (one `write_small` max per iteration, via `mem::replace(&mut self.phase, Phase::Done)`)**:
       - **`Phase::Init(root)`** → `self.phase = Phase::Fragment(root.begin())` (`root` already has lifetime `'a`).
       - **`Phase::Fragment(frag)`**:
         - `Null` → `write_small(b"null")`, `phase = StepStack`.
         - `Bool(b)` → `write_small(if b { b"true" } else { b"false" })`, `phase = StepStack`.
         - `U64(n)` / `I64(n)` → `let mut b = itoa::Buffer::new(); write_small(b.format(n).as_bytes())`, `phase = StepStack`.
         - `F64(n)` → `if n.is_finite()` `{ let mut b = zmij::Buffer::new(); write_small(b.format_finite(n).as_bytes()) }` else `write_small(b"null")`, `phase = StepStack`.
         - `Str(s)` → `write_small(b"\"")` (opening quote emitted **once** here), `phase = Str { s, pos: 0, after: AfterStr::Value }`.
         - `Seq(seq)` → `write_small(b"[")`, `stack.push(Layer::Seq { seq, first: true })`, `phase = StepStack`.
         - `Map(map)` → `write_small(b"{")`, `stack.push(Layer::Map { map, first: true })`, `phase = StepStack`.
       - **`Phase::Str { s, pos, after }`**:
         - If `pos == s.len()`:
           - `AfterStr::Value` → `write_small(b"\"")`, `phase = StepStack`.
           - `AfterStr::MapKey(val)` → `write_small(b"\":")`, `phase = Fragment(val.begin())` (`val` already has lifetime `'a`).
         - Else (`pos < s.len()`):
          - **Linear-time windowed scan ($O(N)$, never rescanning the tail)**: Retain the verbatim 256-entry `ESCAPE` lookup table (`BB`, `TT`, `NN`, `FF`, `RR`, `QU`, `BS`, `U`) and **lowercase** `HEX_DIGITS = *b"0123456789abcdef"` already in `midiserde/src/reqwest/ser.rs` so escaped output matches `miniserde::json::to_string` and `serde_json` byte-for-byte. Compute `max_scan = (s.len() - pos).min(sink.remaining())` and slice `window = &s.as_bytes()[pos..pos + max_scan]`. Find `run = window.iter().position(|&b| ESCAPE[b as usize] != 0).unwrap_or(window.len())`.
          - If `run > 0`: `sink.write_unescaped(&window[..run])` and set `phase = Str { s, pos: pos + run, after }`.
          - Else (`ESCAPE[s.as_bytes()[pos] as usize] != 0`): format the 2-byte (`\b`, `\t`, `\n`, `\f`, `\r`, `\"`, `\\`) or lowercase 6-byte (`\u00xx`) escape into a stack `[u8; 6]`, call `sink.write_small(esc)`, and set `phase = Str { s, pos: pos + 1, after }` (closing quote runs on a subsequent iteration so `spill` is never written twice).
       - **`Phase::StepStack`**:
         - `stack.last_mut()` is `None` → `self.phase = Phase::Done; break;`.
         - `Some(Layer::Seq { seq, first })`:
           - Uses elided-lifetime `extend_lifetime!` (matching `miniserde::json::ser` so `transmute` severs the mutable borrow of `self.stack`):
             ```rust
             // SAFETY invariant: `seq` remains on `self.stack` and is neither mutated
             // nor dropped until `next` (and all fragments derived from it) finishes.
             let next = unsafe { extend_lifetime!(seq.next() as Option<&dyn Serialize>) };
             ```
           - `Some(next)` → if `*first` `{ *first = false; }` else `{ sink.write_small(b","); }`; `self.phase = Phase::Fragment(next.begin())`.
           - `None` → **`self.stack.pop()` immediately**, `sink.write_small(b"]")`, `self.phase = Phase::StepStack` (one `]` per iteration so deep `]]]]` never overflows `spill` at `buffer_size = 1`).
         - `Some(Layer::Map { map, first })`:
           - Uses elided-lifetime `extend_lifetime!`:
             ```rust
             // SAFETY invariant: `map` remains on `self.stack` and is neither mutated
             // nor dropped until `key` and `next` finish serializing.
             let entry = unsafe {
                 extend_lifetime!(map.next() as Option<(Cow<str>, &dyn Serialize)>)
             };
             ```
           - `Some((key, next))` → if `*first` `{ *first = false; sink.write_small(b"\""); }` else `{ sink.write_small(b",\""); }`; `self.phase = Phase::Str { s: key, pos: 0, after: AfterStr::MapKey(next) }`.
           - `None` → **`self.stack.pop()` immediately**, `sink.write_small(b"}")`, `self.phase = Phase::StepStack`.
       - **`Phase::Done`** → `break;`.
  3. **Unified final-frame eager `Done` check (runs after BOTH `spill`-only drains and `drive`)**:
     ```rust
     if self.spill.pos == self.spill.len
         && matches!(self.core.phase, Phase::StepStack)
         && self.core.stack.is_empty()
     {
         self.core.phase = Phase::Done;
     }
     ```
     Because Step 1 falls through to Step 3 even when draining `spill` alone filled `out` (e.g. the 4th byte of `null` at `buffer_size = 1`), `is_finished()` (`matches!(self.core.phase, Phase::Done) && self.spill.pos == self.spill.len`) **always** turns `true` on the exact final data frame—never requiring an extra empty poll.

### 4.3 `JsonBody<T>`: Single Root Borrow, Unwind-Safe `Drop`, Length Guard & `Sync`/`Send` (`body.rs`)

```rust
pub struct JsonBody<T> {
    inner: SyncWrapper<BodyInner<T>>,
    pool: Arc<BufferPool>,
    body_id: u64,
    expected_total: Option<u64>,  // Some(total) for to_sized_body, None for chunked
    emitted_bytes: u64,
    done: bool,
}

struct BodyInner<T> {
    // Field declaration order is load-bearing: `serializer` MUST drop before `value`!
    serializer: SerializerState<'static>,
    value: ValueBox<T>,
}

struct ValueBox<T>(NonNull<T>);
```

1. **Miri Stacked/Tree Borrows soundness (single root reference)**:
   - In `JsonBody::new(value: T, ...)`:
     1. `let raw: *mut T = Box::into_raw(Box::new(value));`
     2. Derive the single shared borrow **once**: `let root: &'static dyn Serialize = unsafe { &*(raw as *const T) };`
     3. Construct `BodyInner { serializer: SerializerState::new(root), value: ValueBox(unsafe { NonNull::new_unchecked(raw) }) }`.
   - `ValueBox(NonNull<T>)` is **never dereferenced again** during `poll_frame`—every `poll_frame` only touches `&mut inner.serializer`. Consequently, `root`'s `SharedReadOnly` borrow tag and all child borrows stored in `SerializerCore::stack` remain continuously valid across arbitrary polls and moves of `JsonBody<T>`, until `BodyInner` drops `serializer` first and `ValueBox::drop` finally calls `unsafe { drop(Box::from_raw(self.0.as_ptr())) }`.
   - `JsonBody<T>` is unconditionally **`Unpin`**, implements `fmt::Debug` (without requiring `T: Debug`), is **`Sync`** with zero `unsafe` via `SyncWrapper<BodyInner<T>>`, and has `unsafe impl<T: SendSerialize + Send + Sync> Send for BodyInner<T> {}`.
2. **Non-double-popping unwind-safe LIFO `Drop`**:
   ```rust
   impl Drop for SerializerCore<'_> {
       fn drop(&mut self) {
           struct LifoDrop<'s, 'a>(&'s mut Vec<Layer<'a>>);
           impl Drop for LifoDrop<'_, '_> {
               fn drop(&mut self) {
                   while self.0.pop().is_some() {}
               }
           }
           // Arm `guard` BEFORE replacing `self.phase`: dropping a `Fragment::Seq` /
           // `Fragment::Map` held in `self.phase` can panic, and `self.stack` must still
           // unwind LIFO (split-borrows cleanly with zero `unused_mut` warnings).
           let guard = LifoDrop(&mut self.stack);
           self.phase = Phase::Done;
           while guard.0.pop().is_some() {}
           // On normal completion `guard.0` is already empty (`guard::drop` is a no-op).
           // If `self.phase` drop or a `Layer::drop` panics, `guard::drop` pops remaining layers LIFO.
       }
   }
   ```
   `JsonBody<T>::drop` calls `self.pool.deregister(self.body_id)` before `inner` drops.
3. **`poll_frame`, panic propagation, and `Content-Length` integrity**:
   - **Top-of-`poll_frame` guard**: `let this = self.get_mut(); if this.done { return Poll::Ready(None); }` runs **before** `this.pool.acquire(...)`.
   - Acquires `mut lease: ChunkLease` via `this.pool.acquire(this.body_id, cx.waker())` (returning `Poll::Pending` on `None`).
   - **Panic propagation (never `catch_unwind` into truncated `Ok`)**: Arm a tiny stack guard `struct OnUnwind<'a>(&'a mut bool);` whose `Drop` sets `*self.0 = true` when `std::thread::panicking()`. Call `inner.serializer.fill_chunk(&mut lease.buf, this.pool.buffer_size)`. If user `Serialize` code panics, the panic propagates normally while `OnUnwind` marks `this.done = true` and `ChunkLease::drop` returns `lease.buf` to `this.pool`.
   - Set `this.done = inner.serializer.is_finished()` and `this.emitted_bytes += lease.buf.len() as u64`. (Every valid JSON value is ≥ 1 byte—e.g. `0`—and `fill_chunk`'s unified `Done` check guarantees `lease.buf` is never empty on an unfinished body; `debug_assert!(!lease.buf.is_empty())`.)
   - **Runtime `Content-Length` verification (`if let Some(expected) = this.expected_total`)**:
     - If **`this.emitted_bytes > expected || (this.emitted_bytes == expected) != this.done`**, set `this.done = true` and return `Poll::Ready(Some(Err(StreamError::length_mismatch(expected, this.emitted_bytes))))` (`lease` drops back to the pool).
     - Catching `emitted_bytes == expected && !this.done` on the exact chunk that hits `expected` is critical: once `emitted_bytes == expected` goes out as `Ok`, `hyper`'s length encoder reaches EOF (`dispatch.rs:411`), drops the body without polling again, and would otherwise deliver truncated JSON under a valid `Content-Length`.
   - Return `Poll::Ready(Some(Ok(Frame::data(Bytes::from_owner(lease)))))`.
   - `is_end_stream(&self)` returns `self.done`.
   - `size_hint(&self)` returns `SizeHint::with_exact(0)` when `self.done`, `SizeHint::with_exact(expected - self.emitted_bytes)` when `expected_total` is `Some(expected)`, and `SizeHint::default()` otherwise.

### 4.4 Note on `hyper` Buffering Modes & Backpressure
- Over **plain TCP** (which supports vectored writes) and **HTTP/2**, `hyper` queues `Bytes` frames by reference (`WriteStrategy::Queue`, up to 16 buffers / ~400 KiB in H1, or flow-control window in H2) until the kernel socket drains them. With `2 × 32 KiB` buffers, `BufferPool` directly caps in-flight chunks to 64 KiB and parks serialization via `Poll::Pending`.
- Over transports **without vectored writes** (certain TLS wrappers using `WriteStrategy::Flatten`), `hyper` copies each yielded frame into its own bounded connection write buffer and drops `Bytes` immediately; `ChunkLease` recycles synchronously (`__pending_count()` stays 0) while `hyper`'s connection buffer still bounds total memory and ceases polling `poll_frame` once full.

---

## 5. Verification & Testing Specification

### 5.1 Functional, Soundness & API Integration Tests (`midiserde/tests/reqwest.rs`)

- **SemVer & `SendSerialize` compile checks**:
  - A `#[derive(midiserde::Serialize)]` struct containing a private non-`SendSerialize` field (implementing only `miniserde::Serialize`) compiles cleanly with `json::to_string` without warnings; wrapping that field in `unsafe { AssertSend::new(...) }` enables `to_body`.
  - A generic struct `SkipParam<T>` with `PhantomData<T>` or `#[mini(skip_serializing)]` implements `SendSerialize` even when `T` does not implement `SendSerialize`.
  - Custom `#[mini(with = "...")]` adapter returning `Fragment::Map` preserves non-alphabetical key order identically in both `json::to_string` and `to_body`, and an adapter holding `Rc` inside its temporary `Fragment::Seq` streams safely across threads.
- **Output & length equivalence**: Primitives (including 1-byte `0`), nested structs/arrays/maps, empty containers (`[]`, `{}`, `""`), Unicode, control characters (`\x00..\x1f`), floats (`NaN`/`±Infinity` → `null`, `-0.0`, subnormals, `1e20`), `Shared(Arc::new(v))`, and all `midiserde` attributes (`#[mini(flatten)]`, `#[mini(skip_serializing_if)]`, `#[mini(rename)]`, `#[mini(with = "midiserde::with::base64")]`, `jiff`, `time`) match `midiserde::json::to_string(&v)` byte-for-byte, and `serialized_len(&v)` equals `json::to_string(&v).len() as u64`.
- **`RequestBuilderExt` & HTTP framing tests** (non-wasm) against a local loopback server:
  - `.json_stream(val)` sets `Content-Type: application/json` and `Transfer-Encoding: chunked`.
  - `.json_stream_sized(val)` sets `Content-Type: application/json` and exact `Content-Length: <n>` with **no** `Transfer-Encoding: chunked`.
  - Nondeterministic `Serialize` type (toggling length via `AtomicBool`) under `.json_stream_sized(val)` / `to_sized_http_body` fails with `Err(StreamError)` instead of delivering truncated JSON across **all three** mismatch modes: underflow (`done && emitted < expected`), mid-chunk overflow (`emitted > expected`), and **exact-chunk-boundary overflow** (`buffer_size == first_pass_len`, where chunk 1 lands at `emitted == expected && !done`).
  - Pre-existing `.header(CONTENT_TYPE, "application/vnd.custom+json")` before `.json_stream(val)` is preserved without duplicate `Content-Type` headers. `multipart/form-data` and `application/x-www-form-urlencoded` are replaced with `application/json`.
  - Pre-existing `.body(reqwest::Body::wrap(...))` replaced by `.json_stream(val)` sends the new JSON payload cleanly.
  - Invalid URL before `.json_stream(val)` / `.json_stream_sized(val)` still returns `Err` on `.send().await`.
- **`BodySerializer` pool reuse, concurrency, cancellation, panic & Miri**:
  - Single `BodySerializer::builder().buffer_count(2).buffer_size(4096).build()` reused across 20 sequential requests and 8 concurrent requests; verify clean completion and zero buffer growth.
  - **Woken-waiter cancellation regression**: With `buffer_count = 1` shared by bodies `A`, `B`, `C`, hold `A`'s `Bytes` chunk while `B` and `C` both return `Poll::Pending`, drop `A`'s chunk, immediately drop `B` *without* re-polling `B`, and assert `C` acquires the buffer without hanging.
  - **Panic recovery**: Custom `Serialize` type panicking mid-array inside `std::panic::catch_unwind(AssertUnwindSafe(...))` on a 1-buffer `BodySerializer`; assert subsequent poll on the panicked body returns `Ready(None)` and the buffer returned to the pool so a new `to_body` call succeeds.
  - **Post-completion poll & multi-frame Miri test**: Unit test inside `src/reqwest/` (runnable via `cargo +nightly miri test -p midiserde --features reqwest --lib reqwest::` so Miri skips socket/`tokio` integration tests in `tests/`) polling `JsonBody` at `buffer_size = 1` across multiple frames (`null`, `0`, nested struct/map/vec), dropping `JsonBody` mid-stream while a yielded `Bytes` frame is still alive, and dropping the `Bytes` frame last; plus polling after `None` while all pool buffers are held elsewhere.

### 5.2 50 MiB Synthetic Slow-Consumer & Flat-Heap Test (`midiserde/tests/reqwest_slow_consumer.rs`)

Compiled as its own integration test binary (`#![cfg(all(feature = "reqwest", not(target_arch = "wasm32")))]`) with a dedicated `#[global_allocator]` and run on **`#[tokio::test(flavor = "current_thread")]`** over **plain loopback TCP** (`127.0.0.1:0`) for deterministic heap measurements:

1. **`TrackingAllocator` (`GlobalAlloc` wrapper over `std::alloc::System`)**:
   - Tracks `live_bytes: AtomicUsize` and `peak_live_bytes: AtomicUsize` in `alloc` and `dealloc`, using `GlobalAlloc::realloc`'s default `alloc` + `copy` + `dealloc` implementation so `realloc` never drifts.
   - Provides `reset_peak_to_current()` and uses `saturating_sub` for all baseline comparisons.
2. **Synthetic ≥ 50 MiB Data Structure & Independent Reference Digest**:
   - Deterministic **wide, shallow** `Dataset` constructed **before** baseline measurement, deriving both `midiserde::Serialize` and `serde::Serialize`: `Dataset` contains a flat `Vec<Record>` of ~50,000 shallow `Record` structs (maximum nesting depth ≤ 4, where each `Record` holds a small `RecordMeta` sub-struct, borrowed `String`s, escaped control chars, finite dyadic `Vec<f64>` values like `0.5` / `1.25` / `-42.875`, and `Vec<u64>` → **≥ 50 MiB** JSON). **Do not** construct a 50,000-deep recursive chain, which would push 50,000 `Layer` frames onto `SerializerCore::stack` and overflow both `< 128 KiB` live heap and the call stack. Excludes non-finite floats so `serde_json` succeeds, and excludes `with::base64` so no single field materializes a large `Cow::Owned` string.
   - Sanity-check byte-for-byte parity on 1 `Record` (`midiserde::json::to_string` == `serde_json::to_string`), then stream `serde_json::to_writer(&mut FnvHasherSink, &dataset)` in `O(1)` memory at test runtime to compute the independent expected byte length (`>= 50 * 1024 * 1024`) and 64-bit FNV-1a digest (computed dynamically against the same `Dataset` instance so `serde_json` minor bumps cannot cause spurious hash drift).
3. **Slow Keep-Alive TCP HTTP/1.1 Server (Zero-Heap Consumer)**:
   - Create `socket2::Socket`, set **`SO_RCVBUF = 16 KiB` before `listen()`** (required on macOS so accepted sockets inherit the small receive buffer), and convert to `tokio::net::TcpListener` on `127.0.0.1:0`.
   - Accepts **one HTTP/1.1 keep-alive connection** and processes **two sequential requests** on that socket using only a fixed `[0u8; 8192]` stack buffer (`O(1)` stack parser, zero heap allocations):
     1. Reads the tiny warm-up request body (`Content-Length` or chunked) and replies `HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: keep-alive\r\n\r\n`.
     2. Reads the 50 MiB `Transfer-Encoding: chunked` request body, updating a streaming FNV-1a digest + payload byte count, sleeping `Duration::from_millis(2)` every 256 KiB (~200 pacing ticks, incrementing `pacing_ticks: AtomicUsize`), sampling `ALLOC.live_bytes()` at 10%, 25%, 50%, 75%, and 95% progress, and replying `HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n`.
4. **Warm-Up & Flat-Heap Assertions**:
   - Build `dataset = Arc::new(build_dataset())`, `client = reqwest::Client::builder().no_proxy().build()?`, and `serializer = BodySerializer::default()` (`2 × 32 KiB` eagerly pre-allocated).
   - Send the warm-up POST (`client.post(url).body("{\"warmup\":true}").send().await?`) and drop its `Response` so the keep-alive connection and `hyper`'s `WriteBuf`/`ReadBuf` are already pooled and idle.
   - Snapshot `idle_baseline = ALLOC.live_bytes()` and call `ALLOC.reset_peak_to_current()`.
   - Execute `let resp = client.post(url).json_stream_with(Shared(Arc::clone(&dataset)), &serializer).send().await?; drop(resp);`.
   - **Assert**:
     1. Streamed byte count (`>= 50 MiB`) and FNV-1a digest match `serde_json`'s reference digest byte-for-byte.
     2. `serializer.__pending_count() > 0` **and** `pacing_ticks >= 150` elapsed during the transfer.
     3. **Flat heap during transfer**: `ALLOC.peak_live_bytes().saturating_sub(idle_baseline) < 128 * 1024` across all 50+ MiB (>400× smaller than the payload, with the 10%/25%/50%/75%/95% samples flat within `< 64 KiB` of each other).
     4. **No post-request leak**: `ALLOC.live_bytes().saturating_sub(idle_baseline) < 32 * 1024`.
   - **Threshold calibration note (CI flakiness guidance)**: The `< 128 KiB` peak delta and `< 32 KiB` post-request delta are calibrated for plain loopback TCP on Linux and macOS (accounting for one-time `tokio`/`hyper` task and frame-queue bookkeeping on top of the pre-allocated `2 × 32 KiB` pool). If CI on an unfamiliar platform or allocator flakes on (3) or (4), **check the 10%–95% progress samples first**: as long as those samples stay flat relative to one another (proving $O(1)$ streaming with payload size), loosen the fixed bookkeeping slack constant (`128 KiB → 256 KiB` or `32 KiB → 64 KiB`) rather than modifying pool or serializer logic.

### 5.3 Fuzzing & Property Tests (`midiserde/tests/reqwest_fuzz.rs` + optional `fuzz/`)

1. **Always-on Structure-Aware Property Fuzzing (`midiserde/tests/reqwest_fuzz.rs`)**:
   - Uses `arbtest` + `arbitrary::Arbitrary` (fast default budget in `cargo test --features full`, scalable via `ARBTEST_BUDGET_MS` for soak runs).
   - Combines a dynamic recursive `enum FuzzValue` (`Null`, `Bool`, `U64`, `I64`, `F64`, `Str(String)`, `Array(Vec<FuzzValue>)`, `Map(Vec<(String, FuzzValue)>)` implementing `Serialize + SendSerialize` with a **hand-written depth-bounded `Arbitrary` impl**, `max_depth = 8`, so random generation never stack-overflows) embedded inside compile-time `#[derive(midiserde::Serialize, Arbitrary)]` structs exercising `#[mini(flatten)]` (struct + `BTreeMap`/`HashMap`), `#[mini(skip_serializing_if)]`, `#[mini(rename)]`, `#[mini(with = "midiserde::with::base64")]`, tuples, `Option`, and enums.
   - **Budget-aware parameter pairing** (avoiding $10^6$-frame blowups):
     - Tiny boundary-critical `buffer_size`s (`{1, 2, 3, 5, 6, 7, 19, 20, 21, 23, 24, 25, 31, 32, 33, 64}`) are paired with short (`<= 4 KiB`), escape-dense (`\x00..\x1f`, `\"`, `\\`, `\n`) and multi-byte UTF-8 (`🦀`, `€`) inputs, plus a dedicated deterministic deep-nesting test (`[[[[...]]]]` and `{"a":{"b":...}}` at depth 64 with `buffer_size = 1`).
     - Very long strings (`100 KiB` to `1 MiB` in both map keys and string values) are paired with `buffer_size` in `{64, 512, 4096, 32768}`.
     - `buffer_count` in `1..=4`, driven by an async consumer harness holding up to `buffer_count` `Bytes` frames simultaneously and releasing them in FIFO, LIFO, and interleaved schedules across both `to_http_body` and `to_sized_http_body`.
   - **Invariants checked on every case**:
     - Concatenated frame bytes == `midiserde::json::to_string(&doc).into_bytes()`.
     - `serialized_len(&doc) == expected.len() as u64`.
     - Output parses cleanly via `serde_json::from_slice::<serde_json::Value>`.
     - Every non-final frame has `frame.len() == buffer_size`, every frame is non-empty, `is_end_stream()` is `true` on the final data frame, and no buffer in the pool ever reallocates past its initial capacity.
2. **Optional Coverage-Guided `cargo-fuzz` Target (`fuzz/`)**:
   - If added, `fuzz` must be listed in the workspace root `Cargo.toml`'s `[workspace] exclude = ["fuzz"]` (or declare its own standalone `[workspace]` in `fuzz/Cargo.toml`) so workspace Cargo commands remain unaffected, driving the exact same depth-bounded `Arbitrary` input + invariant oracle under `libfuzzer-sys`.

---

## 6. Ordered Implementation Plan & Milestones

Implementers should execute the specification in these six self-contained stages, verifying each milestone's exit gate before starting the next:

1. **Milestone 1 — Resumable `Sink` Core (`midiserde/src/reqwest/ser.rs`)**:
   - Implement `SerializerCore`, `SerializerState`, `Spill`, and the `Sink` implementations (`ChunkSink`, `CountingSink` for `serialized_len`, and `pub(crate)` `StringSink` for `ser::to_string`). No async, pool, or derive changes yet.
   - **Done when**: Unit tests inside `reqwest::ser` pass (`cargo test --features reqwest`), verifying byte-for-byte parity between `ser::to_string`, `serialized_len`, chunked `fill_chunk` at `limit = 1..=64`, and `miniserde::json::to_string` across primitives (`0`, `null`), control-char escapes (`\x00..\x1f`), floats (`NaN`, `-0.0`, `1e20`), empty containers, and nested maps/arrays.
2. **Milestone 2 — `SendSerialize`, Wrappers & Derive (`midiserde/Cargo.toml`, `midiserde/src/lib.rs`, `derive/src/ser.rs`, `midiserde/tests/compiletest.rs`)**:
   - Set `rust-version = "1.78"` in `midiserde/Cargo.toml`; implement `SendSerialize` (with `#[diagnostic::on_unimplemented(...)]` and core/std/`miniserde::json::Value` impls), `Shared<P>`, `AssertSend<T>` (no `Default`), `midiserde::__private::sanitize_fragment`, and the HRTB `unsafe impl SendSerialize` + `sanitize_fragment` derive emission.
   - **Done when**: `cargo test` and `cargo test --all-features` pass all existing tests plus `trybuild` compile-pass/compile-fail tests in `tests/compiletest.rs` verifying: (a) structs with private non-`SendSerialize` fields still compile cleanly with `json::to_string`, (b) `#[mini(with = "...")]` preserves map key order and allows `!Send` adapter iterators, (c) `AssertSend` has no `Default`, and (d) passing a non-`SendSerialize` type to a `T: SendSerialize`-bounded helper emits the custom `#[diagnostic::on_unimplemented]` message (note: `trybuild` `.stderr` snapshots vary across `rustc` releases and should be treated as refreshable via `TRYBUILD=overwrite cargo test -p midiserde --features full --test compiletest`, following `compiletest.rs`'s existing convention).
3. **Milestone 3 — Buffer Pool & `JsonBody` (`pool.rs`, `body.rs`, `mod.rs`, `Cargo.toml`)**:
   - Add `bytes = "1.10.1"`, `http-body = "1"`, `sync_wrapper = "1.0"` under the non-wasm target gate; implement `BufferPool`, `ChunkLease`, `ValueBox`, `JsonBody`, `StreamError`, `BodySerializer` / `BodySerializerBuilder`, `to_body`, `to_sized_body`, and the `wasm32` `ser::to_string` fallback.
   - **Done when**: Manual-poll unit tests pass under both `cargo test --features full` and `cargo +nightly miri test -p midiserde --features reqwest --lib reqwest::` (scoped to `--lib reqwest::` so Miri skips `tokio`/socket integration tests in `tests/`; covering `buffer_size = 1`, mid-stream body drop before `Bytes` drop, woken-waiter cancellation, panic recovery, and all three `StreamError` length-mismatch modes including `emitted == expected && !done`), and `cargo check --target wasm32-unknown-unknown --features reqwest` succeeds if the target is installed.
4. **Milestone 4 — `RequestBuilderExt` & Loopback HTTP Integration (`mod.rs`, `midiserde/tests/reqwest.rs`)**:
   - Implement `RequestBuilderExt` (`json_stream`, `json_stream_sized`, `json_stream_with`, `json_stream_sized_with`) and the loopback HTTP/1.1 integration suite.
   - **Done when**: `cargo test --features full --test reqwest` and `cargo clippy --all-features --all-targets -- -D warnings` pass cleanly.
5. **Milestone 5 — Structure-Aware Property Fuzzing (`midiserde/tests/reqwest_fuzz.rs`)**:
   - Add `arbitrary` + `arbtest` dev-dependencies, hand-written depth-bounded `FuzzValue`, derived attribute wrappers, and budget-paired chunk/pool schedule fuzzing.
   - **Done when**: `cargo test --features full --test reqwest_fuzz` and a soak run `ARBTEST_BUDGET_MS=2000 cargo test --features full --test reqwest_fuzz` pass with zero failures.
6. **Milestone 6 — 50 MiB Slow-Consumer Flat-Heap Test & License Audit (`midiserde/tests/reqwest_slow_consumer.rs`)**:
   - Add `socket2` + `tokio` dev-dependencies, `TrackingAllocator`, the wide/shallow 50 MiB `Dataset` fixture, the zero-heap keep-alive slow TCP server, and the flat-heap/leak assertions.
   - **Done when**: `cargo test --features full --test reqwest_slow_consumer -- --nocapture`, `cargo test --all-features`, and `cargo deny --offline --all-features check licenses bans sources` all pass cleanly.
