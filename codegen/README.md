# midiserde_codegen

**Your generator already knows the fields. Let it write the JSON code, too.**

Most users should enable `midiserde`'s `codegen` feature and import `midiserde::codegen`. Depend on this crate directly when a host tool should not compile the runtime.

`midiserde_codegen` takes the Rust names, JSON keys and field rules you already have. It gives you ordinary Rust implementations you can inspect, check in or include from `build.rs`. Keep an unknown enum value, preserve fields added by a newer server, and decide exactly what an absent field means. Your users call `json::from_str` and `json::to_string` as usual. They don't need your schema compiler.

Generate JSON implementations for Rust types from a build script or an offline code generator.

## Quick start

The application owns the struct. The build script writes the impls. Runtime version `0.2.0` is the first release with `midiserde::protocol` and `midiserde::codegen`.

```toml
[dependencies]
midiserde = { version = "0.2.0", default-features = false }

[build-dependencies]
midiserde = { version = "0.2.0", default-features = false, features = ["codegen"] }
```

Use Cargo's feature resolver 2 or later so the build script's `codegen` feature stays off the runtime crate. That is the default for edition 2021 packages; a virtual workspace must set `resolver = "2"`.

```rust
// build.rs
use midiserde::codegen::{Field, Object};
use std::{env, fs, path::PathBuf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=build.rs");
    let code = Object::new("Row")
        .field(Field::required("id", "u64").rename("rowId"))
        .field(Field::optional("note", "String").omit_none())
        .build()?;

    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::write(out.join("row_json.rs"), code.to_string())?;
    Ok(())
}
```

```rust
// src/lib.rs
pub struct Row {
    pub id: u64,
    pub note: Option<String>,
}
include!(concat!(env!("OUT_DIR"), "/row_json.rs"));

#[test]
fn row() -> midiserde::protocol::Result<()> {
    let row: Row = midiserde::json::from_str(r#"{"rowId":7}"#)?;
    assert_eq!(row.note, None);
    assert_eq!(midiserde::json::to_string(&row), r#"{"rowId":7}"#);
    Ok(())
}
```

A working copy of this lives in `codegen-tests/build-script`. The offline job-queue demo is `codegen-tests/offline`.

The same builder is available as `midiserde_codegen` for host tools that do not want the runtime:

```toml
[dependencies]
midiserde_codegen = "0.2.0"
```

```rust
use midiserde_codegen::{Field, Object};
```

## Formatter version

`midiserde_codegen` depends on exactly `prettyplease` 0.3.0. Generated files stay byte-identical, and the builder keeps working on Rust 1.71, which cannot read prettyplease 0.3.2. Cargo cannot resolve it together with another crate that needs a newer 0.3 release. If that happens, move the generator into its own package outside that workspace.

## When not to use it

If you handwrite a dozen types, keep `#[derive]`. If you need Serde's format ecosystem, this is not a replacement. If you only need to print `#[derive]`, measure before adding a generator dependency.
