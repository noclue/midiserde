# Oracle

The types and assertions in `src/lib.rs` follow the hand-written reference in
`designs/codegen-reference`. The `impl` blocks in `src/impls.rs` and
`src/other_impl.rs` are produced by `midiserde_codegen`, not by hand.

```sh
cargo test --manifest-path codegen-tests/oracle/Cargo.toml
```
