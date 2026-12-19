# Compile-fail fixtures

Three crates that must not compile: a generated impl for a missing field, an adapter with the wrong signature, and a base64 adapter without the `base64` feature.

```sh
cargo test -p midiserde_codegen --test compile_fail
```
