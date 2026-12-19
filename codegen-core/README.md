# midi-codegen-core

Shared plan, naming, and enum emission used by `midi-internal` (the
`midiserde` derive macros) and `midiserde_codegen`. It turns an explicit
plan — fields, slots, wire keys, direction — into Rust tokens that implement
`midiserde::Serialize` and `midiserde::Deserialize`. Struct emission still
has separate derive and builder lowerings.

This crate does not parse schemas and does not format source. The public
builder is `midiserde_codegen`. The derive macros keep attribute parsing,
spans, and warnings.

It does not depend on the `midiserde` runtime.
