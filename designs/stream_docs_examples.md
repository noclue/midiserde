# Plan: Examples and Documentation for `midiserde::stream`

## 0. How to Read This Document

- **Starting point:** commit `4d6eba2`, the end of `designs/minimize_reqwest.md`. The `stream` feature and module exist, and the code is done. The README, the guide and both changelogs still describe the old `reqwest` feature.
- **Goal:** show people what the module is for and how to use it in real code with reqwest and axum. Explain how it works and how to configure it, so that someone can adopt it in an afternoon and reason about its memory use. Then prepare the 0.1.3 release.
- **No library behavior changes.** Only docs, examples, `deny.toml`, package metadata and version numbers change. If an example needs a change to the library, stop and report.
- **Book URL:** `https://noclue.codeberg.page/midiserde/`. The new chapter is at `https://noclue.codeberg.page/midiserde/stream.html` and the article at `https://noclue.codeberg.page/midiserde/stream_article.html` once deployed.
- **Numbers:** every figure published in the docs comes from a run made during this work, on a stated machine, with the command that produced it. Do not copy figures from the design documents.
- **One source for code:** every code snippet in the book is pulled in from a compiled example with mdbook's `{{#include}}`. Rustdoc snippets are doctests. The README cannot include files, so its two snippets are exact copies of the rustdoc quick-start doctests (§5.1).

### Audiences

| Reader | Needs | Where |
|---|---|---|
| Browsing crates.io or the repo | What it is, why it is better than building a `String`, in 30 seconds | README section |
| Adopting it | Copy-paste setup for reqwest and axum, which constructor to pick, settings | Book chapter, examples |
| Debugging or sizing | How it works, memory, backpressure, errors, threads | Book chapter, rustdoc |
| Reading the API | Each item, with an example | Rustdoc |

## 1. The Pitch

Use this message everywhere, in this order:

1. **The use cases.** Some payloads are big by nature: dumps of large configurations, configuration backups, database exports, and the desired and actual state of infrastructure. Sending or serving them is where memory blows up.
2. **The problem.** `serde_json::to_vec` or `json::to_string` builds the whole document in memory before the first byte is sent. Writing 1 GiB of JSON costs 1 GiB of extra heap, for every request that does it. A server with 10 users downloading such a document at once suddenly needs 10 GiB more.
3. **What `stream` does.** It writes JSON into a body in fixed-size chunks while the transport sends it. Each body keeps at most `buffer_count × buffer_size` of output alive at once: 64 KiB by default, whatever the payload size. The same 10 downloads need 10 × 64 KiB of output buffers.
4. **It fits what you already use.** `JsonBody` is a plain `http_body::Body`. It works with reqwest as a client and with axum or hyper as a server, with one line of glue.
5. **It accepts ordinary types.** Values need `Serialize + Send + 'static`, but the iterators that `Serialize` builds need not be `Send`: serialization runs on a pinned worker thread.

**State precisely what the 64 KiB covers.** It is the serialized output, not the value being serialized. Say so next to every figure, in one sentence:

- The value itself must exist. If it is an in-memory structure of 1 GiB, that is still there. Streaming removes the second copy, the serialized one.
- Concurrent responses can share one value: `Shared(Arc::clone(&value))`. Ten downloads of one catalog hold the catalog once.
- A value whose `Serialize` produces its items as it goes, for example rows generated or read one at a time, needs no full copy at all. Then memory really is flat. Reading rows with blocking I/O inside `Serialize` stalls other bodies on the same worker, so give such a serializer its own workers (`worker_count`).
- Per-body overhead (the task, its channels, one box per nesting level) is several KiB more.

Do not claim it is faster than building a string: it is not measured that way. Claim memory, and show the measurement (§2.3). Be fair to the alternatives: `serde_json::to_writer` can write to an `io::Write`, but connecting that to an async HTTP body takes a thread and a channel, which is what this module packages.

## 2. D1: Runnable Examples

### 2.1 Where

Add three examples to `midiserde_examples/examples/`. That crate is `publish = false` and already holds the other examples, so the README's "run `cargo run -p midiserde_examples --example <name>`" line covers them.

`midiserde_examples/Cargo.toml`:

```toml
midiserde = { path = "../midiserde", features = ["macros", "base64", "chrono", "jiff", "time", "stream"] }
axum = { version = "0.8", default-features = false, features = ["http1", "tokio"] }
reqwest = { version = "0.13", default-features = false }
tokio = { version = "1", features = ["rt-multi-thread", "macros", "net"] }
http-body-util = "0.1"
```

`reqwest` without default features has no TLS. That is enough for examples on `127.0.0.1`. Say in each example's header comment that a real client normally keeps reqwest's default features.

### 2.2 `deny.toml`

axum's router depends on `matchit`, licensed `MIT AND BSD-3-Clause`, and `deny.toml` does not allow BSD-3-Clause. Add `exclude-unpublished = true` under `[graph]`, with a comment: unpublished workspace members, such as `midiserde_examples`, are not checked; the published crate and its dev-dependencies still are.

This was checked in a throwaway worktree of `4d6eba2` with axum added to `midiserde_examples`: without the key, `cargo deny --all-features check licenses` failed on `matchit`; with it, the check passed.

### 2.3 The three examples

Each example is self-contained: it binds `127.0.0.1:0`, runs its server and client in one process, prints what happened, and exits with status 0. No network access, no arguments, under 150 lines. Mark the parts the book includes with `// ANCHOR: name` and `// ANCHOR_END: name` comments (§4.2).

**`stream_axum.rs`: serving a large JSON response.**

- A `Product` type with `#[derive(midiserde::Serialize, midiserde::Deserialize)]` and a catalog of 100,000 products in an `Arc<Vec<Product>>`, built once at startup.
- Application state holds the catalog and one `BodySerializer` built with `BodySerializer::new()`. Show that the serializer is cheap to clone and lives in state.
- Two routes. `GET /products` returns `ser.to_body(Shared(Arc::clone(&catalog)))`, which is chunked. `GET /products/sized` returns `ser.to_sized_body(..)`, which has a `Content-Length`. Both set `Content-Type: application/json`. Anchor: `handler`.
- `main` calls both routes with reqwest and prints, for each: status, `Transfer-Encoding` or `Content-Length`, byte count, and that the body parses back into `Vec<Product>` with `midiserde::json::from_str` and has 100,000 entries.
- Then 10 concurrent downloads of `/products`, to show the use case in §1: one shared catalog, one serializer, 10 bodies. Print that all 10 completed with the same byte count.

**`stream_reqwest.rs`: uploading a large JSON request.**

- A small axum receiver, `POST /ingest`, reads the whole body with `axum::body::to_bytes(body, usize::MAX)`, parses it, and answers with the record count. Say in a comment that the receiver buffers only to keep the example short.
- An `Event` type and 200,000 generated events.
- One `BodySerializer` from the builder, with `buffer_size(64 * 1024)`, stored and reused. Anchor: `serializer`.
- Three uploads: one chunked with `ser.to_body`; one sized with `ser.to_sized_body`; and four concurrent uploads of `Shared(Arc::clone(&events))` from clones of the serializer, joined with `tokio::join!` or `JoinSet`. Anchor: `upload`. Each attaches with `.header(CONTENT_TYPE, "application/json").body(reqwest::Body::wrap(..))`.
- The client is built with `.timeout(Duration::from_secs(30))`. A comment says why: the library sets no timeouts, so the application does.
- Prints each upload's count from the receiver.

**`stream_memory.rs`: the memory claim.**

- A counting `#[global_allocator]` that tracks live and peak bytes, as in `tests/stream_slow_consumer.rs`.
- The JSON size comes from the `STREAM_MEMORY_MIB` environment variable, default 100.
- Two values, each measured two ways from a reset peak:
  - **In memory:** a `Vec` of records built before measuring, passed as `Shared(Arc::clone(&value))`.
  - **Generated:** a type whose `Serialize` returns a `Seq` that builds each record when asked, keeping only the current one in the iterator. Nothing is built before measuring.
  - **Way 1:** `midiserde::json::to_string(&value)`, then drop the string.
  - **Way 2:** drain `midiserde::stream::to_body(..)` with `http_body_util::BodyExt::frame`, dropping each frame before the next. Count the bytes and check they equal `serialized_len`.
- Print a table: value kind, way, JSON size, and peak over the starting live heap, in bytes and in KiB or MiB.
- A comment says what it does not show: transport buffers, sockets and the `Content-Length` pass are not included, and the peak for streaming includes the worker's channels and task.

Run `stream_memory` in release on an idle machine three times at the default size, and record the figures, the machine and the commit for §4, §5 and the article. Then run it once with `STREAM_MEMORY_MIB=1024`, for the 1 GiB figure in §1. Building a 1 GiB string can briefly need about twice that while it grows; skip that run if the machine has under 8 GiB free, and say so. If the streaming peak is not far below the string peak, stop and report before writing any docs.

### 2.4 Done when

- `cargo run -p midiserde_examples --example stream_axum`, `--example stream_reqwest` and `--release --example stream_memory` each exit 0 and print the expected counts.
- `cargo clippy --workspace --all-features --all-targets -- -D warnings` passes; it builds the examples.
- `cargo deny --all-features check licenses bans sources` passes.

## 3. D2: Rustdoc

### 3.1 Module docs, reordered

Today `src/stream/mod.rs` opens with threads, panics and stack sizes. Reorder it so a reader sees how to use it first. Keep every statement the current text makes; the buffer spec and `minimize_reqwest.md` require them. Only move and group them, and add the new parts marked *new*.

1. **Summary**, two sentences: what it does, and the memory bound. *New.*
2. **`# Quick start`**: the `Cargo.toml` line (`midiserde = { version = "0.1", features = ["stream"] }`), the reqwest doctest that exists today (`no_run`, compiled), and the axum snippet (`ignore`). Add one sentence pointing to the `stream_axum` and `stream_reqwest` examples in the repository, and one linking to the book chapter at `https://noclue.codeberg.page/midiserde/stream.html` for a longer guide. *Moved and expanded.*
3. **`# Chunked or sized`**: the current framing paragraph, plus when to pick sized: the receiver needs `Content-Length` (some object stores and proxies), or you want a length check. And the cost: the value is walked twice. *Expanded.*
4. **`# Configuration`**: a table of the three builder settings: default, what it bounds, when to change it. Then a doctest that builds a serializer with all three set and makes one body. It runs, which starts worker threads; that is fine. *New.*
5. **`# Output buffers and memory`**: today's section, with its subsections "Holding frames" and "Buffers and values can outlive a request".
6. **`# Errors`**: `StreamError::LengthMismatch` and `SerializerStopped`, and what the peer sees. A chunked body that fails sends no final chunk, so the peer sees a cut-off body. A sized body that fails falls short of its `Content-Length`. Either way the transport reports an error and the request or response fails. *New wording; the facts are in today's docs and tests.*
7. **`# Threads and runtime`**: today's paragraphs on the worker thread, its Tokio runtime, `Drop` on the worker, stack size and `RUST_MIN_STACK`, slow `Serialize`, background threads and `fork()`, and `wasm32`.

Every intra-doc link must resolve (`RUSTDOCFLAGS="-D warnings"`). Do not link to reqwest or axum.

### 3.2 Item docs

- `BodySerializer`: one sentence on when to use it over the one-shot functions (custom settings, dedicated workers, reuse), and a short doctest.
- `JsonBody`: one line on attaching it, pointing to the quick start.
- `to_body`, `to_sized_body` and the methods of the same names: point to `# Chunked or sized`.

### 3.3 Done when

The gate in §8 passes, and the module docs render in this order on `cargo doc --open`.

## 4. D3: Book Chapter

### 4.1 Files

- New: `docs/src/stream.md`, titled "Streaming JSON over HTTP".
- `docs/src/SUMMARY.md`: add it after the Usage Guide.
- `docs/src/index.md`: add a bullet under "What's here" pointing to it, with a one-line summary.

### 4.2 Code in the book

Pull every code block from the examples, for example:

````markdown
```rust,ignore
{{#include ../../midiserde_examples/examples/stream_axum.rs:handler}}
```
````

Use `rust,ignore`, because the book is not tested with `mdbook test`. The examples crate compiles the code. The only hand-written blocks are `Cargo.toml` snippets.

### 4.3 Outline

1. **Why stream.** The pitch (§1), with the `stream_memory` figures in a small table, the machine and the command.
2. **Quick start.** `Cargo.toml`; serving with axum (`handler` anchor); uploading with reqwest (`upload` anchor). How to run the full examples.
3. **How it works.** One diagram, as an ASCII block in a `text` fence. The book has no mermaid preprocessor. It shows the transport polling `JsonBody` on its own thread, `JsonBody` sending an empty chunk to a producer pinned on a worker thread, the producer filling it and sending it back, and the frame going to the transport. When the transport drops the frame, the chunk's slot is free again. Then three short paragraphs:
   - **Demand-driven:** nothing is serialized until the transport asks for the next frame, so a slow peer slows serialization instead of growing memory.
   - **One limit per body:** at most `buffer_count` chunks alive. A body that holds all of its chunks waits for one to be dropped, without affecting other bodies.
   - **Why a worker thread:** the value's `Serialize` and `Drop` run there, so iterators need not be `Send`. The worker threads are shared by default.
4. **Chunked or sized.** A table: framing, headers, cost, what happens on a length change.
5. **Configuration.** The three settings in a table. Then guidance:
   - Keep one `BodySerializer` in application state and clone it.
   - `buffer_size`: larger means fewer frames and polls; 16 KiB to 256 KiB keeps one poll short.
   - `buffer_count`: 2 is enough for a transport that drops each frame after writing it. More lets a transport queue more, and raises what a stalled peer can hold.
   - `worker_count`: give a separate serializer its own workers when some values are slow to serialize or drop, so they do not delay others.
6. **Memory and backpressure.** The per-body bound and what it excludes; no total limit; what the application owns (concurrency, timeouts, total memory). Why `send()` returning does not free the buffers and the value, and the same on a server with a client that stops reading. The `Body::collect` trap: a consumer that keeps every frame waits forever once it holds `buffer_count` of them.
7. **Errors.** As in §3.1 item 6, with what a reqwest caller and an axum handler each see.
8. **Caveats.** A short list linking to the rustdoc for detail: thread-locals and tracing spans are not on the worker; no `block_on` or spawning in `Serialize`; `Drop` runs on the worker, with its stack size; `fork()`; no `wasm32`, and how a crate that also targets `wasm32` enables the feature only for other targets; Rust 1.85.
9. **Performance.** The `stream_throughput` harness: what it measures, how to run it, and one table from a run made during this work, with the machine and the commit. Say that it measures serialization and handoff, not the network.

### 4.4 Done when

- `mdbook build docs -d ../target/book-check` succeeds with no warnings, and every `{{#include}}` resolves. Do not run `mdbook build docs` without `-d`: `docs/book` is a git worktree of the `pages` branch, and mdbook would delete its contents. `deploy.sh` publishes the book; the maintainer runs it.
- Each figure in the chapter states its machine and command.

## 5. D4: README, Guide, Changelogs, Metadata

### 5.1 README and guide

`docs/src/guide.md` mirrors the README from "Why midiserde?" on. Make the same changes to both.

- **Use cases:** add a bullet. "**Large documents over HTTP** — dumps and backups of configurations, database exports, desired and actual infrastructure state. Stream them through reqwest, axum or hyper with 64 KiB of output buffering per transfer, instead of building the whole JSON in memory: 1 GiB of JSON needs 64 KiB, not 1 GiB, and 10 concurrent users need 640 KiB, not 10 GiB." Follow it with the one-sentence caveat from §1 that the value itself is not included. Use the measured figures (§2.3); if they do not support this wording, change the wording, not the figures.
- **New section "Streaming JSON over HTTP"**, after "Built-in `with` modules": three sentences of pitch; the `Cargo.toml` line; the reqwest and axum snippets, copied exactly from the rustdoc quick start; and links to the book chapter (`https://noclue.codeberg.page/midiserde/stream.html`), the article, the examples and docs.rs.
- **Runnable examples line:** add `stream_axum`, `stream_reqwest`, `stream_memory`.
- **Feature table:** the `reqwest` row becomes `stream`: "Streaming JSON into an `http_body::Body`, for reqwest, axum and hyper. Requires Rust 1.85. Does not support `wasm32`." The `full` row says "except `stream`".
- **`wasm32` paragraph and its `Cargo.toml` snippet:** `reqwest` becomes `stream`.

### 5.2 Changelogs

`CHANGELOG.md` and `docs/src/changelog.md`, under "Unreleased": replace the `reqwest` entry with a `stream` entry. It covers: what it does; `JsonBody` as a plain `http_body::Body` for reqwest, axum and hyper; `to_body` and `to_sized_body` and `BodySerializer`; the per-body limit and no total limit; values need not have `Send` iterators; no `wasm32`; and the Rust version, as confirmed in §5.3. Drop the note about `icu_normalizer` through `url` unless §5.3 still finds it: reqwest is no longer a dependency.

### 5.3 Check "Requires Rust 1.85"

The docs say it in four places. Check it before publishing:

```sh
rustup toolchain install 1.85
cargo +1.85 check -p midiserde --features stream
```

Run it in a separate worktree with its own target directory. If it fails because a dependency's newest version needs a newer Rust, report which crate and version, and whether an older version that still meets `Cargo.toml` builds. Then state the true minimum in the docs. Do not change dependency versions in `Cargo.toml` in this plan.

### 5.4 Package metadata

- **Keywords** in `midiserde/Cargo.toml`: crates.io allows at most five, and there are five today (`serialization`, `json`, `miniserde`, `derive`, `serde`). To add `streaming` and `http`, drop `serialization` and `derive`: `keywords = ["json", "serde", "miniserde", "streaming", "http"]`. `derive` is still covered by the description and the category `development-tools::build-utils`.
- **`homepage`:** delete it from `midiserde/Cargo.toml` and `derive/Cargo.toml`. It repeats `repository`, and Cargo warns about that (`cargo::redundant_homepage`). The warning must be gone from every Cargo command afterwards.

### 5.5 Done when

- `grep -rn reqwest README.md docs/src CHANGELOG.md` finds only mentions of reqwest as something you can use the body with, and no `features = ["reqwest"]`.
- The README's two snippets are identical to the rustdoc quick-start snippets.
- The gate passes.

## 6. D5: Article

New page `docs/src/stream_article.md`, linked from `SUMMARY.md` after the flatten article and from `index.md`. A brief article, about 1,500 to 2,500 words, in the voice of `flatten_article.md`. Code comes from the examples by `{{#include}}`; figures come from §2.3 and the harness, each with machine and command.

Outline:

1. **The problem, with a story.** A service that exports configuration backups or infrastructure state. Each export builds the whole JSON string; with a few concurrent users memory jumps by gigabytes. The 1 GiB and 10 users arithmetic from §1.
2. **Use cases.** Configuration dumps and backups, database exports, desired and actual infrastructure state, large API responses.
3. **What it looks like.** The axum handler and the reqwest upload, and the `stream_memory` table.
4. **Configuration.** The three settings and when to change them, briefly; link to the book chapter for detail.
5. **Key design choices.**
   - Pull-driven: the transport asks for each chunk, so a slow peer slows serialization instead of growing memory.
   - Serialization pinned to a worker thread. The first version serialized inside `poll_frame` on whatever thread polled it, which forced `Send` proofs on every type and some `unsafe`. Pinning removed both. (Commits `a15a670` and `02d0bb1`; `designs/stream_serializer.md`.)
   - Buffers per body, after one stalled upload was seen holding buffers that another upload needed. (`designs/per_upload_buffers.md`.)
   - A semaphore instead of a hand-written pool, and a plain `http_body::Body` instead of reqwest-specific helpers, to stay small. (`designs/minimize_reqwest.md`.)
6. **Trade-offs.** A thread hop per chunk; a new allocation per chunk instead of reuse; no total memory limit across bodies, which stays the application's job; buffers and the value can outlive a request on a stalled connection; sized bodies walk the value twice; no `wasm32`.
7. **Future directions.** Streaming deserialization, reading a large JSON body without buffering it, if there is demand. Say how to ask for it: an issue on Codeberg. Name nothing else as planned.

*Done when:* the book builds (§4.4) and every figure in the article states its machine and command.

## 7. D6: Prepare Release 0.1.3

Prepare only. Publishing, tagging and deploying the book are outward-facing, and the maintainer does them.

- **Versions:** `midiserde`, `midi-internal` (`derive/`) and `midiserde_examples` become `0.1.3`.
- **Pin `midi-internal` exactly:** `midiserde`'s dependency becomes `version = "=0.1.3"`. Today's `version = "0.1.2"` means `^0.1.2`, so Cargo may pick any later 0.1 release of the derive crate. The derive's generated code calls items in `midiserde`, so a newer `midi-internal` could emit code that an older `midiserde` lacks, and users could not fix it from their side. serde pins `serde_derive` exactly for this reason. From now on, the two crates are always released together with the same version, and every release updates the pin. Add a comment above the dependency saying so. `derive/` has no code change since 0.1.2, but the 0.1.2 release bumped all three together, and removing `homepage` changes its manifest, which crates.io only shows after a publish.
- **Changelogs:** in both, "Unreleased" becomes "0.1.3", like the "0.1.2" heading.
- **Checks**, all passing:

  ```sh
  cargo package -p midi-internal --list
  cargo package -p midiserde --list
  cargo publish -p midi-internal --dry-run
  ```

  `cargo publish -p midiserde --dry-run` cannot pass until `midi-internal` 0.1.3 is on crates.io, because it resolves the dependency from the registry. Run `cargo package -p midiserde --no-verify` instead, and say so in the report. Check that the `midiserde` package contains `README.md` and no `designs/`, `target/` or `wip/` files.
- **Hand the maintainer this order:** `cargo publish -p midi-internal`; then `cargo publish -p midiserde`; then `git tag v0.1.3` and push the tag; then `./deploy.sh` for the book.

## 8. Gate

For every milestone:

```sh
cargo fmt --all --check
cargo test --all-features
cargo clippy --workspace --all-features --all-targets -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p midiserde --all-features --no-deps
cargo deny --all-features check licenses bans sources
cargo run -p midiserde_examples --example stream_axum
cargo run -p midiserde_examples --example stream_reqwest
mdbook build docs -d ../target/book-check
```

The examples and the book build apply once D1 and D3 have added them. One commit per milestone, made only if the maintainer has asked for commits.

## 9. Decisions

| Decision | Outcome |
|---|---|
| Book URL | `https://noclue.codeberg.page/midiserde/` (§0) |
| Keywords | `json`, `serde`, `miniserde`, `streaming`, `http` (§5.4) |
| `homepage` | Removed from both published manifests (§5.4) |
| Version | 0.1.3 for `midiserde` and `midi-internal`, with `midi-internal` pinned as `=0.1.3` (§7) |
| Article | Yes, D5 (§6) |

## 10. Out of Scope

Library behavior, the harness's measurements, publishing and tagging (the maintainer does them, §7), and the S4 test cleanup left over from `minimize_reqwest.md`.
