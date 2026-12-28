# Offline generator

Resolves the job model in Rust and writes two files per SDK: `src/generated/types.rs` and `src/generated/impls.rs`. `--check` compares those files and does not write. A duplicate JSON key fails before any checked-in file is replaced.

The generator enables `midiserde`'s `codegen` feature and imports `midiserde::codegen`. A host tool that should not compile the runtime can depend on `midiserde_codegen` instead.

```sh
cargo run --manifest-path codegen-tests/offline/generator/Cargo.toml -- --check
cargo test --manifest-path codegen-tests/offline/generator/Cargo.toml
```
