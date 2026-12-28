# Generating JSON impls

Enable `midiserde`'s `codegen` feature and import `midiserde::codegen`. The builder writes `Serialize` and `Deserialize` for types you already declare. It does not parse a schema. Pass Rust names, JSON keys, and field rules. It returns ordinary Rust source.

Handwritten types keep using `#[derive]`. A build script writes impls into `OUT_DIR`. An offline generator checks those impls into an SDK, and the SDK's only JSON dependency is `midiserde` with the default features off. Host tools that should not compile the runtime can depend on `midiserde_codegen` directly.

The build script below is the one in `codegen-tests/build-script`. The wire name for `id` comes from `schema.txt`, so a model change rebuilds without `cargo clean`.

```toml
[dependencies]
midiserde = { version = "0.2.0", default-features = false }

[build-dependencies]
midiserde = { version = "0.2.0", default-features = false, features = ["codegen"] }
```

```rust
{{#include ../../codegen-tests/build-script/build.rs}}
```

```rust
{{#include ../../codegen-tests/build-script/src/lib.rs}}
```

Use Cargo's feature resolver 2 or later so the build script's `codegen` feature stays off the runtime crate. That is the default for edition 2021 packages; a virtual workspace must set `resolver = "2"`.

`Field::optional` is a Rust `Option`. It does not look for the letters `Option` in the type. `.omit_none()` drops a missing note on the way out. `.null_as_none()` accepts JSON null on the way in. A required field cannot use either flag.

Unknown object keys can be ignored, rejected, or stored in one `BTreeMap<String, json::Value>`. A string enum is closed unless you name a fallback variant. `Other("queued")` writes `"queued"` and reads back as the known variant.

The runtime these impls call is `midiserde` 0.2.0 or newer. That release adds `midiserde::protocol`, which is the same `Serialize` and `Deserialize` the derive macros use.
