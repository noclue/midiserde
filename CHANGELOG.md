# Changelog

## 0.2.0

### Improvements

- **`transcode`**: convert a borrowed `Serialize` source into an owned `Deserialize` target without building JSON text or a `Value` tree. More than 128 nested containers is an error. `protocol::Error` does not say whether conversion failed because of depth, a missing field, or a type mismatch. Check a discriminator before converting.
- **`midiserde::protocol`**: public re-exports of the miniserde visitor modules, `make_place`, `Error`, and `Result`. Generated code and the derive macros use this path. Derives can still name a local `midiserde` crate, including `extern crate self as midiserde`.
- **Derives need only `midiserde`.** A crate that uses the derive macros no longer has to list `miniserde` as a direct dependency.
- **`midiserde::codegen`**: optional re-export of the builder. Enable the `codegen` feature in a build script or offline generator. Runtime crates leave it off.
- **`midiserde_codegen` 0.2.0**: a builder for build scripts and offline generators. It returns formatted `Serialize` and `Deserialize` impls for types the caller already declares. Unknown object keys can be ignored, rejected, or captured. String enums can keep an open fallback. Optional fields choose null and omission explicitly.
- **`midi-codegen-core` 0.2.0**: the shared plan, naming, and enum emitter behind the derive macros and `midiserde_codegen`. Struct emission still has separate derive and builder lowerings. It is a normal library and does not depend on the runtime.

The four published crates share version 0.2.0. The runtime and `midi-internal` stay pinned to the same version. Generated headers name midiserde 0.2.0 as the minimum runtime. The host crates build on Rust 1.71. Generated source follows the runtime's existing feature floors.

The lowest accepted dependency versions are now miniserde 0.1.44, chrono 0.4.35 and time 0.3.37. miniserde 0.1.44 changed how `json::to_string` writes some floats (`1e+20`, earlier `1e20`), and streamed output matches that form.

### Breaking changes

- **`to_value` returns `Result<Value>`** instead of `Value`. Add `?` or `.unwrap()` to each call. It also stores non-negative signed integers as `Number::U64`, as parsing JSON text does, where it used to store `Number::I64`.
- **Depth limits on `from_value` and `to_value`.** Both, and `replay_value_to_visitor`, return an error above 128 nested containers, like `transcode`. They used to recurse without a check, so deep data could overflow the stack and abort the process.
- **Enum derives use `midiserde::` paths.** They used to name `miniserde`, so an enum derive also worked in a crate that renames the `midiserde` dependency and lists `miniserde`. Struct derives never did. With `mini = { package = "midiserde", .. }`, add `extern crate mini as midiserde;` at the crate root. Struct derives then work too.

### Fixes

- **tiny_http `TE` parsing**: a request whose long `TE` header mixes `q=NaN` with ordinary q-values no longer aborts the process. The helper panicked, and dropping the unanswered request panicked again. tiny_http 0.12 itself still panics on such a header, which unwinds only the thread that handles the request. Any `q=NaN` now selects a sized body.
- **Derive field names**: a field named after a constant or variant in scope, such as `None`, compiles. A field with its own `#[allow(non_snake_case)]` compiles under `deny(warnings)`. A type whose raw lifetime matches a generated name compiles.
- **`midiserde_codegen`**: array-length attributes, overflowing lengths, empty generic brackets, keyword paths, and `crate` / `self` inside type arguments are rejected. `super::super::codec` is accepted.

## 0.1.3

### Improvements

- **`stream` feature**: stream a `Serialize + Send + 'static` value as JSON into an `http_body::Body` (`JsonBody`) for reqwest, axum, and hyper. `to_body` sends a chunked body; `to_sized_body` sets `Content-Length` after one length pass. `BodySerializer` holds buffer settings and worker threads and can be cloned and reused. Output buffering is limited per body to `buffer_count × buffer_size` (64 KiB by default), with no total limit across bodies. Serialization and `Drop` run on a worker thread, so the iterators `Serialize` builds do not have to be `Send`. The feature requires Rust 1.85 and does not support `wasm32`. The `full` feature does not include it.
- **`blocking` feature**: `JsonReader` implements `std::io::Read` and serializes on the caller's thread into the buffer passed to `read`. It borrows the value, starts no threads, and is not `Send`. `to_reader` has no length. `to_sized_reader` walks the value once and reports that length from `content_length`. A sized reader whose second pass has a different length returns `InvalidData` carrying `LengthMismatch`, instead of the bytes that would complete a wrong body. When the body is too long, `actual` is a lower bound, and a mismatch found exactly at the declared length reports `actual == expected + 1`. The feature requires Rust 1.78 and supports `wasm32`. `full` includes it.
- **`ureq` feature**: `blocking::ureq::RequestBuilderExt` sends that reader as a ureq request body. `send_json_stream` is chunked. `send_json_stream_sized` sets `Content-Length`. Both set `Content-Type: application/json` when it is absent, and refuse a `Content-Length` or `Transfer-Encoding` already on the builder. The feature depends on ureq 3.6, requires Rust 1.85, and does not support `wasm32`. `full` does not include it.
- **`tiny_http` feature**: `blocking::tiny_http::{json_response, respond_json}` build a JSON response. `Framing::Chunked` is sent as sized on HTTP/1.0 and when the request's `TE` header resolves to `identity`, because an unsized identity body makes tiny_http buffer the whole JSON. `Framing::Sized` leaves a failed body shorter than `Content-Length`, except when `TE` forces chunked framing, and except on a keep-alive connection where the next response can be written into that gap. The feature requires Rust 1.78 and does not support `wasm32`. `full` does not include it.

## 0.1.2

### Improvements

- **`jiff` feature**: `midiserde::with::jiff::{rfc3339, timestamp, signed_duration}` adapt `jiff::Timestamp` and `jiff::SignedDuration`. They write the same JSON as jiff's own serde support and parse with jiff's parsers: a `Display` timestamp string in UTC, Unix seconds truncated toward zero, and an ISO 8601 duration string (`"PT1.5S"`). The feature requires Rust 1.85 and does not bundle time zone data.
- **`time` feature**: `midiserde::with::time::{rfc3339, timestamp, duration}` adapt `time::OffsetDateTime` and `time::Duration`. They write the same JSON as `time::serde::rfc3339`, `time::serde::timestamp`, and `Duration`'s serde impl: RFC 3339 with the offset kept, Unix seconds rounded down, and a `[seconds, nanoseconds]` array with matching signs. Values RFC 3339 cannot express are written in `time`'s ISO 8601 form instead of failing, and read back. The feature requires Rust 1.88.
- **`time_delta` reads its own negative output**: `time_delta` writes −1.5 seconds as `[-1, -500000000]`, which it used to reject. It now reads that form as well as chrono's `[-2, 500000000]`. What it writes is unchanged.
- **`timestamp` rejects integers above `i64::MAX`**: they used to wrap to negative timestamps.
- **docs.rs shows every adapter**: the crate is documented with all features enabled, and each `with` module is labelled with the feature it needs. Before, only the default `macros` feature was documented.
- **Warnings for attribute mistakes**: two fields with the same JSON key, and `rename` or `with` on a flatten field in a Serialize-only derive (both are ignored), now raise a compile-time warning. They compiled silently before. `#[allow(deprecated)]` on the field, the struct, or a module silences them. Keys inside a flattened struct are not checked. They will be errors in a future release. The warnings use the `deprecated` lint, which is how a derive can warn on stable Rust.
- **Flattened maps deserialize each value once**: a `HashMap`/`BTreeMap` flatten field reads values straight into the map's value type instead of buffering them as `json::Value` and replaying them. A repeated key still keeps its last value, but every occurrence must now have the right type: `{"a":"x","a":1}` into a flattened `BTreeMap<String, u32>` is an error, as it is when deserializing that map directly. It used to succeed.

### Fixes

- **`skip_serializing_if` no longer drops the next field**: when a field was skipped, the field after it was left out too, so `{a: None, b: 1, c: 2}` was written as `{"c":2}` and could not be read back. Structs with `#[mini(flatten)]` were not affected.
- **Generic structs derive `Deserialize`**: `#[derive(Deserialize)] struct Wrap<T> { v: T }` failed with E0310. Only the flatten support impl needs `T: 'static` now; the `Deserialize` impl keeps its usual bounds.
- **`from_value` reads non-negative signed numbers into unsigned types**: `to_value` stores signed integers as `Number::I64` even when they are non-negative, and replaying those always called `Visitor::negative`, so `from_value::<u32>(&to_value(&5i32))` failed. `to_value`'s output is unchanged. Two related changes: replaying a non-negative `I64` into `Value` or `Number` now gives `Number::U64`, which is what parsing the same JSON text gives (the JSON text is unchanged); and an `I64` too large for a smaller signed type, such as `5000000000` into `i32`, is now an error instead of being truncated, as it already was when parsing JSON.
- **`with` works on generic fields**: `#[mini(with = "...")]` on a field whose type uses a type parameter failed with "cannot find type `T`" in the Serialize derive.

### Deprecations

- **chrono adapters**: `midiserde::with::{rfc3339, timestamp, time_delta}` are deprecated in favor of the `jiff` and `time` adapters, because chrono is unmaintained ([RUSTSEC-2026-0543](https://rustsec.org/advisories/RUSTSEC-2026-0543.html)). Their JSON format is unchanged. Naming one by its full path in `#[mini(with = "midiserde::with::...")]` now raises a deprecation warning at the attribute; the derive used to hide deprecation of `with` modules. `#[allow(deprecated)]` on the field, the struct, or an enclosing module silences it. Other paths are not checked. A `use` alias (`use midiserde::with::rfc3339;` then `with = "rfc3339"`) warns at the `use` instead. A renamed dependency (`with = "midi::with::rfc3339"`) does not warn at all.

### Dependencies

- **`base64` 0.23**: The optional `base64` dependency is now 0.23 (was 0.22). `midiserde::with::base64` still encodes `Vec<u8>` with the standard alphabet and padding, so existing JSON is unchanged. The `base64` feature now requires Rust 1.71 (was 1.48).
- **`syn` 3**: The derive crate (`midi-internal`) now depends on `syn` 3. `#[mini(...)]` attribute syntax is unchanged. `syn` 3 requires Rust 1.71, the same floor as `syn` 2.0.119.
- **Criterion 0.8**: Benchmarks now use Criterion 0.8 and `std::hint::black_box`. This dependency is dev-only.

## 0.1.1

### Breaking changes

- `#[mini(flatten = "field1, field2, ...")]` field lists are now **ignored** (previously required when combining multiple struct flattens). Existing code using field lists still compiles but the lists have no effect. Remove them at your convenience.

### Improvements

- **Streaming flatten deserialization**: Struct flatten fields are now deserialized via `FlattenMap::accepts_key` routing, eliminating the buffer-and-replay double-parse overhead. Only HashMap/BTreeMap flatten fields still use buffering.
- **Streaming flatten serialization**: All flatten fields (struct and map) are now serialized via `SerializeMapBuilder::create_ser_map`, streaming entries directly without an intermediate `Value` allocation. Midiserde adds `SerializeMapBuilder` impls for `HashMap` and `BTreeMap`, extracting the `Fragment::Map` from their existing `miniserde::Serialize::begin()`, so map flatten no longer uses `to_value` + buffer.
- **Multiple struct flattens**: Any number of `#[mini(flatten)]` struct fields are supported in a single parent, with no ordering constraints and no field-list annotations.
- **New public traits**: `FlattenMap<T>`, `FlattenDeserialize`, and `SerializeMapBuilder` are generated for every derived struct, enabling efficient programmatic flatten composition.
- **Compile-time validation**: At most one map (HashMap/BTreeMap) flatten field is allowed per struct; a clear error is emitted otherwise.
