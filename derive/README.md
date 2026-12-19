# midi-internal

Proc-macros re-exported by [`midiserde`](https://docs.rs/midiserde) as `Serialize` and `Deserialize`.

Depend on `midiserde` and enable its `macros` feature. This crate is an implementation detail of that feature: it parses `#[mini(...)]` attributes and emits the same JSON implementations as `midiserde_codegen`.
