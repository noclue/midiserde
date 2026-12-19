# Build script

The application owns `Row`. `build.rs` reads `schema.txt` and writes the JSON impl into `OUT_DIR`.

```sh
cargo test --manifest-path codegen-tests/build-script/Cargo.toml
```

`tests/regen.rs` changes `schema.txt` in a copy and rebuilds without `cargo clean`.
