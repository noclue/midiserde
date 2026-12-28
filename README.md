# midiserde

**When serde is too much and miniserde is not enough.**

A set of utilities that enhance [miniserde](https://github.com/dtolnay/miniserde) to provide more of the serde functionality—without the bloat.

## Why midiserde?

[miniserde](https://github.com/dtolnay/miniserde) gives you JSON serialization with a tiny dependency footprint and no proc-macro-heavy codegen. But it stops short of the convenience many projects need: derive macros, field attributes, value conversion, and common type adapters.

[serde](https://serde.rs/) gives you everything—but at a cost. Its trait-based design and extensive monomorphization can blow up binary size and compile times, especially when you have hundreds or thousands of serializable types.

**midiserde** fills the gap: miniserde's lean core, plus the ergonomics you expect.

### Use cases

- **Embedded and WebAssembly** — Strip serde monomorphization bloat, slash executable size, and cut compile times. Miniserde's simpler trait design generates far less monomorphized code than serde's.
- **Large API bindings** — SDKs and clients with thousands of data types can reduce bloat by many megabytes by switching to miniserde + midiserde instead of serde.
- **Lightweight services** — Fast builds and smaller binaries without sacrificing attribute-based customization.
- **Large documents over HTTP** — dumps and backups of configurations, database exports, desired and actual infrastructure state. Stream them through reqwest, axum or hyper with at most 64 KiB of output buffering per transfer, instead of building the whole JSON in memory. Each transfer is limited to 64 KiB of those buffers while it is live. Measured on an Apple M5 with 32 GiB of RAM, streaming 1.00 GiB of JSON added 212 KiB above the live heap on the call that starts the worker pool, and building the string added 1.00 GiB. That 64 KiB is the serialized output, not the value: an in-memory document is still there, and streaming removes the serialized copy.

## Installation

```toml
[dependencies]
midiserde = "0.1"
```

The `macros` feature is enabled by default, providing `Deserialize` and `Serialize` derive macros.

For runnable examples, run `cargo run -p midiserde_examples --example <name>` with: `rename`, `defaults`, `flatten`, `skip`, `skip_serializing_if`, `custom_with`, `base64`, `chrono`, `jiff`, `time`, `two_stage`, `stream_axum`, `stream_reqwest`, `stream_memory`, `blocking_ureq`, `blocking_tiny_http`.

## Writing a generator?

Three ways to get `Serialize` and `Deserialize`:

- Handwrite a dozen types and `#[derive]` them.
- Your generator already knows the fields. Enable `midiserde`'s `codegen` feature in `build.rs` and write the impls to `OUT_DIR`.
- Or run that generator offline and check the Rust into the SDK. Downstream crates then depend only on `midiserde` with the default features off.

```toml
[dependencies]
midiserde = { version = "0.2.0", default-features = false }

[build-dependencies]
midiserde = { version = "0.2.0", default-features = false, features = ["codegen"] }
```

```rust
// build.rs
use midiserde::codegen::{Field, Object};
```

Use Cargo's feature resolver 2 or later so the build script's `codegen` feature stays off the runtime crate. That is the default for edition 2021 packages; a virtual workspace must set `resolver = "2"`.

The `codegen` feature depends on exactly `prettyplease` 0.3.0, so Cargo cannot resolve it together with a crate that needs a newer 0.3 release. The [codegen README](codegen/README.md#formatter-version) explains why and what to do.

Host tools that should not compile the runtime can depend on [`midiserde_codegen`](https://docs.rs/midiserde_codegen) directly.

Already generating Rust structs? Generate the JSON implementations in the same pass. The job-queue demo under `codegen-tests/offline` ships a client, changes the server, and shows what still parses.

## Usage

### Derive macros

Use `#[derive(Deserialize)]` and `#[derive(Serialize)]` with the `#[mini(...)]` attribute namespace:

```rust
use midiserde::{json, Deserialize, Serialize};

#[derive(Deserialize, Serialize)]
struct Config {
    name: String,
    port: u16,
}

let config = Config { name: "api".into(), port: 8080 };
let j = json::to_string(&config);
let parsed: Config = json::from_str(&j)?;
```

Derives name the crate `midiserde`. If you rename the dependency, for example `mini = { package = "midiserde", .. }`, add `extern crate mini as midiserde;` at the crate root.

### Customization options

All attributes use the `#[mini(...)]` namespace. See `midiserde_examples` for full examples of each.

**`#[mini(rename = "json_key")]`** — Map a different JSON key to this field (or enum variant). Useful for camelCase APIs (`displayName`) or API naming conventions.

**`#[mini(default)]`** — When the field is missing during deserialization, use `Default::default()`. Requires `T: Default`.

**`#[mini(default = "path::to::func")]`** — When the field is missing, call a custom function `fn() -> T` instead of `Default::default()`. The function path must be a valid Rust path (e.g. `default_timeout_ms` or `my_module::defaults::retries`). No `T: Default` bound is required.

**`#[mini(with = "module::path")]`** — Custom serialization/deserialization. The module must provide `begin(out: &mut Option<T>) -> &mut dyn Visitor` and `serialize(value: &T) -> Fragment`. See the built-in `with` modules or `custom_with` example.

**`#[mini(flatten)]`** — Two modes:

1. **Struct flatten**: Inline a nested struct's fields into the parent JSON object (e.g. pagination metadata at the top level). Multiple struct flattens are supported with no ordering constraints.
2. **Map flatten**: Use `HashMap<String, Value>` or `BTreeMap<String, Value>` to capture unknown JSON keys (at most one per struct).

Key routing is automatic: each struct knows its own fields via `FlattenMap::accepts_key`, so no field lists are needed — even when mixing multiple struct flattens with a map flatten. All flatten serialization is zero-copy streaming via `SerializeMapBuilder` (no intermediate `Value`): struct flattens use the derived impl, and HashMap/BTreeMap flattens use midiserde's built-in impls. See `midiserde_examples` -> `flatten` for the full pattern.

**`#[mini(skip)]`** — Skip both serialization and deserialization. The field always uses `Default::default()` on deserialize.

**`#[mini(skip_serializing)]`** — Omit the field when serializing; still deserialize it if present in JSON.

**`#[mini(skip_deserializing)]`** — Never read from JSON; always `Default::default()`. The field is still serialized.

**`#[mini(skip_serializing_if = "path")]`** — Call a `fn(&T) -> bool`; omit the field when serializing if it returns `true`. Common: `Option::is_none`, `Vec::is_empty`, or a custom predicate.

```rust
// Quick reference
#[derive(Deserialize, Serialize)]
struct ApiResponse {
    #[mini(rename = "displayName")]
    display_name: String,
    #[mini(default)]
    count: u32,
    #[mini(skip_serializing_if = "Option::is_none")]
    friend: Option<String>,
}
```

### `to_value` and `from_value`

Miniserde doesn't ship `from_value`/`to_value`. Midiserde does — the miniserde equivalent of `serde_json::from_value` and `serde_json::to_value`:

```rust
use midiserde::{json, from_value, to_value, Deserialize, Serialize};

#[derive(Deserialize, Serialize)]
struct Dog {
    name: String,
    breed: String,
}

// Two-stage: parse to Value, then deserialize to concrete type
let value: miniserde::json::Value = json::from_str(r#"{"name": "Rex", "breed": "Golden Retriever"}"#)?;
let dog: Dog = from_value(&value)?;

// Serialize to Value for inspection or further processing
let value = to_value(&dog)?;
```

Useful for extra-field capture, polymorphic buffers, and conditional deserialization.

### `transcode`

`transcode` converts a borrowed `Serialize` source into an owned `Deserialize` target by feeding serialization events directly to the target visitor. It does not build JSON text or a `Value` tree. The caller selects the target:

```rust
use midiserde::{json, protocol, transcode, Deserialize, Serialize};

#[derive(Deserialize, Serialize)]
struct Base {
    kind: String,
    #[mini(flatten)]
    extra: std::collections::BTreeMap<String, json::Value>,
}

#[derive(Deserialize, Serialize)]
struct InvalidClient {
    kind: String,
    challenge: String,
}

fn details(error: &Base) -> protocol::Result<InvalidClient> {
    if error.kind != "invalid_client" {
        return Err(protocol::Error);
    }
    transcode(error)
}
```

This is structural conversion, not a cast. Success means only that the target accepted the emitted events, so check a discriminator first.

More than 128 nested containers is an error, including inside captured or ignored extras, so a value that `json::from_str` accepted can still fail here. The limit is 128 today. A later release may raise it. Callers must not rely on deeper data being rejected.

`from_value` and `to_value` have the same limit.

`protocol::Error` carries no detail, so a caller cannot tell a depth rejection from a missing field or a type mismatch.

Keys are forwarded in source order. Duplicates are neither collapsed nor merged. A derived source emits both keys when its flattened map repeats a declared field. A generated source omits captured keys that match a declared field. A derived target keeps the last value. A generated target rejects a repeated declared key through `transcode` and text, but accepts the tree's collapsed value. Derived → generated can therefore fail here and succeed through the tree.

Numbers follow protocol events. miniserde's JSON text writer emits `null` for non-finite floats, so `NaN` into `Option<f64>` gives `Some(NaN)` here and `None` through text. Finite floats arrive bit for bit, while miniserde 0.1.46's text round trip can change them: `1.4000000000000001` reads back as `1.4`.

A release measurement on `aarch64-apple-darwin` with rustc 1.100.1, converting a prebuilt source into the same target, found `transcode` faster than both `json::to_string` → `json::from_str` and `to_value` → `from_value` on a flat DTO, a base error with nested extras converted to a typed child, a 1,000-entry `BTreeMap<String, String>`, and a `Vec` of 1,000 objects. Direct conversion also used no more allocation operations, requested bytes, or peak live bytes than either other path. The string map gained least over text, about 1.2×, because most of that work is copying keys and values. The base-to-child case was about 1.4× over text.

### Built-in `with` modules

Ready-made adapters for common types. Enable via features:

| Module | Feature | Type | JSON representation |
|--------|---------|------|----------------------|
| `midiserde::with::base64` | `base64` | `Vec<u8>` | Base64 string |
| `midiserde::with::jiff::rfc3339` | `jiff` | `jiff::Timestamp` | String from jiff's `Display`, in UTC: `"2024-02-21T14:30:00.5Z"` |
| `midiserde::with::jiff::timestamp` | `jiff` | `jiff::Timestamp` | Unix seconds, truncated toward zero |
| `midiserde::with::jiff::signed_duration` | `jiff` | `jiff::SignedDuration` | ISO 8601 duration: `"PT30S"`, `"-PT1.5S"` |
| `midiserde::with::time::rfc3339` | `time` | `time::OffsetDateTime` | RFC 3339, offset kept: `"2024-02-21T09:30:00-05:00"` |
| `midiserde::with::time::timestamp` | `time` | `time::OffsetDateTime` | Unix seconds, rounded down |
| `midiserde::with::time::duration` | `time` | `time::Duration` | `[seconds, nanoseconds]`, same sign: −1.5s is `[-1, -500000000]` |
| `midiserde::with::rfc3339` | `chrono` (deprecated) | `chrono::DateTime<Utc>` | RFC 3339, UTC written as `+00:00` |
| `midiserde::with::timestamp` | `chrono` (deprecated) | `chrono::DateTime<Utc>` | Unix seconds, rounded down |
| `midiserde::with::time_delta` | `chrono` (deprecated) | `chrono::TimeDelta` | `[seconds, nanoseconds]`: −1.5s is written `[-1, -500000000]`; chrono's `[-2, 500000000]` is also read |

The jiff and `time` adapters write the same JSON as each crate's own serde support (`Timestamp` / `SignedDuration`'s serde impls, `jiff::fmt::serde::timestamp::second`, `time::serde::rfc3339`, `time::serde::timestamp`, and `time::Duration`'s serde impl), and parse with that crate's own parsers. JSON written by a serde-based service reads back unchanged, and the reverse.

The crates' formats differ from each other, so switching crates can change the JSON:

- **Instants as strings:** jiff converts to UTC and is lenient on input (it also accepts a space separator, omitted seconds, and `[time-zone]` annotations). `time` keeps the offset and requires full RFC 3339 (seconds and an offset), though it also accepts a space separator. Values RFC 3339 cannot express, such as years outside `0000..=9999`, are written in `time`'s ISO 8601 form instead of failing; see the `with::time::rfc3339` docs.
- **Unix seconds before 1970:** jiff truncates (−1.5s is `-1`); `time` and chrono round down (`-2`).
- **Durations:** jiff writes an ISO 8601 string, `time` a `[seconds, nanoseconds]` array.

The chrono adapters are deprecated since 0.1.2, because chrono is unmaintained ([RUSTSEC-2026-0543](https://rustsec.org/advisories/RUSTSEC-2026-0543.html)). They keep the JSON format of earlier releases but get no new features, and naming one by its full `midiserde::with::...` path in `#[mini(with = ...)]` raises a deprecation warning. To keep one field on chrono while you migrate, put `#[allow(deprecated)]` on that field (or on the struct or module). Use `allow`, not `expect`: the warning comes from code the derive generates, so an `expect` on the field is reported as unfulfilled.

```toml
[dependencies]
midiserde = { version = "0.1", features = ["base64", "jiff", "time"] }
```

```rust
#[derive(Deserialize, Serialize)]
struct Event {
    #[mini(with = "midiserde::with::jiff::rfc3339")]
    created_at: jiff::Timestamp,          // JSON: "2024-02-21T14:30:00Z"
    #[mini(with = "midiserde::with::time::timestamp")]
    updated_at: time::OffsetDateTime,     // JSON: 1708525800
}

#[derive(Deserialize, Serialize)]
struct Payload {
    #[mini(with = "midiserde::with::base64")]
    data: Vec<u8>,
}

#[derive(Deserialize, Serialize)]
struct Config {
    #[mini(with = "midiserde::with::jiff::signed_duration")]
    retry_after: jiff::SignedDuration,    // JSON: "PT30S"
    #[mini(with = "midiserde::with::time::duration")]
    timeout: time::Duration,              // JSON: [30, 0]
}
```

## Streaming JSON over HTTP

Some documents are large by nature: configuration dumps and backups, database exports, and the desired and actual state of infrastructure. `json::to_string` builds the whole document before the first byte is sent. `midiserde::stream` writes that JSON into an `http_body::Body` in fixed-size chunks while reqwest, axum, or hyper sends it, so each transfer keeps at most 64 KiB of output buffers by default.

```toml
midiserde = { version = "0.1", features = ["stream"] }
```

```rust
use midiserde::stream::BodySerializer;

let ser = BodySerializer::new();
let response = client
    .post("http://localhost:8080/items")
    .header(reqwest::header::CONTENT_TYPE, "application/json")
    .body(reqwest::Body::wrap(ser.to_body(value)))
    .send()
    .await?;
```

```rust
// In an axum handler:
([(CONTENT_TYPE, "application/json")], axum::body::Body::new(ser.to_body(value)))
```

The [book chapter](https://noclue.github.io/midiserde/stream.html) is a longer guide, and [the article](https://noclue.github.io/midiserde/stream_article.html) is the story of why the module is shaped this way. `stream_axum` and `stream_reqwest` in the examples crate are complete programs. The API docs are at [docs.rs](https://docs.rs/midiserde/latest/midiserde/stream/index.html).

## Blocking streaming

`midiserde::blocking` writes the same JSON through `std::io::Read`. [`JsonReader`](https://docs.rs/midiserde/latest/midiserde/blocking/struct.JsonReader.html) borrows the value and serializes it on the caller's thread, into the buffer passed to `read`. It starts no threads and does not require `Send`. `to_reader` has no length. `to_sized_reader` walks the value once so a transport can set `Content-Length`.

```toml
midiserde = { version = "0.1", features = ["ureq"] }
```

```rust
use midiserde::blocking::ureq::RequestBuilderExt;

agent.post(url).send_json_stream(&value)?;
agent.post(url).send_json_stream_sized(&value)?;
```

```rust
use midiserde::blocking::tiny_http::{respond_json, Framing};

respond_json(request, 200, &value, Framing::Sized)?;
```

`Framing::Sized` is the framing that lets a client see a failed response as an incomplete transfer. The [book chapter](https://noclue.github.io/midiserde/blocking.html) covers the value contract, what a client sees when sending fails, and the tiny_http choices the helpers exist to get right. `blocking_ureq` and `blocking_tiny_http` in the examples crate are complete programs.

## Features

| Feature | Default | Description |
|---------|---------|-------------|
| `macros` | yes | Enable `Deserialize` and `Serialize` derive macros |
| `codegen` | - | Re-export `midiserde_codegen` as `midiserde::codegen` for build scripts and offline generators |
| `base64` | - | `midiserde::with::base64` for `Vec<u8>` |
| `jiff` | - | `with::jiff::{rfc3339, timestamp, signed_duration}`. Requires Rust 1.85. Time zone data is not included. |
| `time` | - | `with::time::{rfc3339, timestamp, duration}`. Requires Rust 1.88. |
| `chrono` | - | Deprecated. `rfc3339`, `timestamp`, `time_delta` for chrono types |
| `stream` | - | Streaming JSON into an `http_body::Body`, for reqwest, axum and hyper. Requires Rust 1.85. Does not support `wasm32`. |
| `blocking` | - | Streaming JSON through `std::io::Read`. Requires Rust 1.78. Supports `wasm32`. |
| `ureq` | - | `blocking::ureq` helpers for a ureq request body. Requires Rust 1.85. Does not support `wasm32`. |
| `tiny_http` | - | `blocking::tiny_http` helpers for a tiny_http response. Requires Rust 1.78. Does not support `wasm32`. |
| `full` | - | All wasm-compatible runtime features, including `blocking`. Handy for tests. Host-side `codegen` stays off, as do `stream`, `ureq` and `tiny_http`. |

The `stream`, `ureq` and `tiny_http` features do not build on any `wasm32` target. `blocking` does. If your crate also targets `wasm32`, enable `stream`, `ureq` or `tiny_http` only in a target-specific dependency table. This needs Cargo's feature resolver 2 or later (the default for edition 2021 packages; a virtual workspace must set `resolver = "2"`):

```toml
[dependencies]
midiserde = "0.1"

[target.'cfg(not(target_arch = "wasm32"))'.dependencies]
midiserde = { version = "0.1", features = ["stream"] }
```

## License

Apache-2.0
