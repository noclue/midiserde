# midiserde

**When serde is too much and miniserde is not enough.**

midiserde is a companion crate for [miniserde](https://github.com/dtolnay/miniserde) that brings serde-like ergonomics — derive macros, field attributes, flatten, value conversion — without serde's monomorphization cost.

We built it while porting [vim_rs](https://github.com/noclue/vim_rs), a VMware vSphere SDK with roughly 7,000 serializable types, from serde to miniserde. The results: release build time dropped from 19 minutes to 6, and the binary shrank from 40 MB to 12 MB. midiserde exists so you can make the same move without giving up the attributes you rely on.

## What's here

- **[Usage Guide](./guide.md)** — Installation, derive macros, all `#[mini(...)]` attributes, built-in adapters, and feature flags.
- **[Streaming JSON over HTTP](./stream.md)** — Serve or upload a large JSON document through reqwest, axum, or hyper, with a fixed output buffer.
- **[Blocking streaming](./blocking.md)** — Serve or upload a large JSON document through ureq, tiny_http, or anything that takes `std::io::Read`, with no worker thread and no `Send`.
- **[Building #\[flatten\]: a Rust ownership puzzle](./flatten_article.md)** — A deep-dive into the technical challenges of implementing `#[mini(flatten)]` for a trait-object serialization framework, including borrow checker battles, benchmark comparisons with serde_json, and the design of the `FlattenMap` / `SerializeMapBuilder` traits.
- **[Streaming large JSON without a second copy](./stream_article.md)** — Why a configuration export builds a second copy of itself, and how a chunked body avoids that.
- **[Generating JSON impls](./codegen.md)** — Write `Serialize` and `Deserialize` from a build script or an offline generator, without a schema parser.
- **[What happens when the server ships first?](./server_first.md)** — How a compiled client keeps reading after the server adds a field or an enum value.
- **[Changelog](./changelog.md)** — Release history.

## Links

- [crates.io](https://crates.io/crates/midiserde)
- [Source (GitHub)](https://github.com/noclue/midiserde)
- [API docs (docs.rs)](https://docs.rs/midiserde)
