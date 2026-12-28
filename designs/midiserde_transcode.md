# `midiserde::transcode` — convert Rust values without building a JSON tree

**Status:** implemented and measured on `topic/transcode` on 20 December 2026. Additive public API. Independent runtime change; listed under 0.2.0. Neither the [codegen milestone](midiserde_codegen.md) nor the vCenter Automation client depends on it. Recorded measurements are in [Recorded results](#recorded-results).

## 1. User contract

Convert a borrowed `Serialize` source into an owned `Deserialize` target by feeding the source's serialization events directly to the target's visitor. Do not create JSON text, a `json::Value` tree or an intermediate event buffer. The caller selects the target.

```rust
pub fn transcode<T: Deserialize>(source: &dyn Serialize) -> protocol::Result<T>
```

One type parameter lets callers write `transcode::<Target>(&source)` or infer the target from an assignment. Accept an existing `&dyn Serialize`. No `Clone`, `Default`, `Send`, `'static` or derive requirement on the source. No source borrow escapes through the result.

For example, an SDK receives a base error with an open string discriminator and flattened unknown fields. Only one error kind needs a typed `challenge`:

```rust
// Today, inside the branch that checked the discriminator:
let details: InvalidClient = midiserde::from_value(&midiserde::to_value(&error)?)?;

// Proposed replacement:
let details: InvalidClient = midiserde::transcode(&error)?;
```

The base serializer emits the captured `challenge` as an ordinary member. The child reads it into its declared field and can capture remaining extras. A missing required `challenge` fails conversion. The base remains available. The reverse direction keeps child-only fields only when the base decoder captures them, for example in a flattened map; otherwise they are ignored and lost.

**This is structural conversion, not a cast.** Two siblings may have identical fields. Success proves only that the target accepted the emitted events, not that the discriminator identified that type. Keep the tag check in application code. A caller needing only one already captured `Value` should continue to use `from_value` on that member: it already skips the `to_value` half of the tree path.

`protocol::Error` carries no detail, so a caller cannot tell a depth rejection from a missing field. The rustdoc and guide must state:

- more than 128 nested containers is an error, including inside captured or ignored extras, so a value that `json::from_str` accepted can still fail here;
- `from_value` and `to_value` have the same limit (section 3);
- success does not prove the type, so check the tag first;
- the error does not say which of these happened.

`protocol::Result` and `miniserde::Result` are the same type. Use `midiserde::protocol::Result` in the signature, rustdoc, README and guide for this function.

## 2. Scope and integration

- Implement a private module in `midiserde/src/transcode.rs` and re-export the function at the [crate root](../midiserde/src/lib.rs) beside `to_value` and `from_value`. Use the existing `protocol::{ser, de, Error, Result}` types. Available with `default-features = false`; no new feature, dependency, MSRV bump or change to generated code.
- Support handwritten, derived and offline-generated implementations through the same protocol. No changes to `miniserde`, derive macros, host builders, adapters or existing [value helpers](../midiserde/src/value.rs).
- No type registry, discriminator dispatch, internally tagged enum derive, extension trait, schema knowledge, raw JSON preservation, asynchronous I/O or new error type. Do not special-case `Value` as either endpoint; it works through its ordinary trait impls. As a source it is already sorted and deduplicated.
- No `unsafe`. Put `#![deny(unsafe_code)]` in the module, as `json_stream` does. Do not import `json_stream`: it is compiled only with `stream` or `blocking`.

## 3. Driving the two protocols

Use one non-generic private driver. Keep the public generic wrapper small so many target types share the traversal code.

```rust
const MAX_DEPTH: usize = 128;

fn drive(source: Fragment<'_>, target: &mut dyn Visitor, depth_left: usize) -> Result<()>
```

The wrapper passes `MAX_DEPTH`. Nothing outside this function may depend on it being recursive (see section 4).

1. Start `out: Option<T>` at `None`. Obtain `T::begin(&mut out)` and drive it from `source.begin()`. Do not seed a missing-field default at the root. Return `out.ok_or(Error)` **only after** the entire drive succeeds. A visitor that returns success without producing a root is an error. A visitor that writes a root and later reports an error still fails.
2. For `Null`, `Bool` and `Str`, call `null()`, `boolean(b)` and `string(s.as_ref())`. Borrow both borrowed and owned `Cow` contents for the call. Do not clone keys or strings in the driver.
3. Route `U64` and **nonnegative** `I64` to `nonnegative(u64)`, negative `I64` to `negative(i64)`. Follow [value replay](../midiserde/src/value.rs), including signed zero as integer zero. Pass `F64` to `float` unchanged, including `-0.0`, NaN and infinities. The target decides which events it accepts.
4. For `Seq`, take one level from the depth budget, then open `visitor.seq()?` once. For each `source.next()` item obtain `target.element()?`, then drive the item's `begin()` into that visitor before advancing the source. End with `target.finish()?`, including for empty sequences.
5. For `Map`, take one level from the depth budget, then open `visitor.map()?` once. For each `(key, value)` from `source.next()`, obtain `target.key(key.as_ref())?`, drop the key, then drive `value.begin()` into that visitor. End with `target.finish()?`, including for empty maps. A target ignoring a field still receives the complete subtree through its ignore visitor.
6. Propagate the first failure immediately. Do not advance the source, begin a rejected child, call `finish` on a failed or unfinished container, retry via another conversion path or expose a partial result. End child borrows before advancing either parent. Drop unfinished children before parents on error or unwind. Within one container, drop the target builder before the source iterator: declare the source first and let normal scoping do it. Do not catch user panics.

The `&str` passed to `key()` is valid only for that call. The `de::Map` signature already enforces this: safe code cannot store the reference, so dropping the key early cannot break a safe target.

`finish` is essential: map and sequence builders may commit the last pending slot, validate required fields or publish the output only there. Never infer completion from a populated slot. The driver must not replay `begin()` to count, probe or preallocate.

### Observable differences from other paths

- **Depth:** more than 128 nested containers is an error. `from_value` runs on the same `drive` and `to_value` is `transcode::<Value>`, so both have the same limit. miniserde's text reader and writer keep their stacks on the heap, so they accept deeper input.
- **Order and duplicates:** forward every key in source order, as the text path does. `to_value` sorts object keys and collapses duplicates; `transcode` does neither. The two frontends differ here:
  - A derived source emits both keys when its flattened map repeats a declared field. A generated source omits captured keys that match a declared field.
  - A derived target keeps the last value on all three paths. A generated target rejects a repeated declared key through `transcode` and text, but accepts the tree's collapsed value.
  - So derived → generated can fail here and succeed through the tree. This needs a captured key that repeats a declared field, which parsing does not produce but editing the map can.
  Do not deduplicate, reinterpret wire names or merge extras.
- **Numbers:** the contract is protocol events, not parsing formatted digits. In particular miniserde's JSON text writer emits `null` for non-finite floats; this driver follows `Value` replay instead, so `NaN` into `Option<f64>` gives `Some(NaN)` here and `None` through text. Finite floats arrive bit for bit, while miniserde 0.1.46's text round trip can change them: `1.4000000000000001` reads back as `1.4`. No range coercion, float formatting or conversion of numeric strings by the driver.
- **Adapters and omissions:** wire renames, skipped fields, null policies, adapters and flattening are those of the source serializer and target decoder. An omitted or previously discarded field cannot be recovered. Converting a type to itself need not be an identity operation.
- **Cost:** one traversal of the emitted events, with driver state proportional to active nesting, not total size. Source and target protocol boxes, adapter temporaries, destination strings, collections and captured extras can still allocate. No zero-copy or zero-allocation promise.

## 4. Depth limit and upgrade path

**Decision:** safe recursion with a hard limit of **128 simultaneously open maps and sequences combined**.

- A scalar has depth zero; the root container counts as one. A scalar inside the 128th container succeeds.
- Reject the 129th container with `protocol::Error` before opening its destination builder, even inside an ignored value. The source may already have created the rejected fragment; drop it unread.
- Siblings do not consume each other's budget. Count containers, not fields, elements or bytes.
- `serde_json`'s default is one lower: it accepts 127 nested containers and rejects the 128th. The difference is deliberate, not an off-by-one to fix.

The limit constrains the bridge. It does not bound recursion inside user codecs or `Drop`, or a source that never ends.

### Why recursion

Prototype measurements on `aarch64-apple-darwin`, from the top of the conversion to a leaf at depth 128:

| Build | Per level | At depth 128 | Share of a 256 KiB stack |
|---|---:|---:|---:|
| Release | 192 B | 24,737 B | 9% |
| Debug | 1,072 B | 138,128 B | 53% |

An iterative driver used no extra stack per level, but it needs `unsafe`, makes one more allocation, and was 1-28% slower on the section 6 fixtures. At this depth it buys nothing. At 1,000 levels recursion would need about 1 MiB in debug builds, so a much higher limit does need the iterative driver.

### What can change later

- Document the limit as 128 today and say that a later release may raise it. Callers must not rely on deeper data being rejected. Lowering it is a breaking change.
- Keep `MAX_DEPTH` private. No public constant, parameter, feature or environment variable.
- The driver is private, so replacing it does not change the API. A replacement must keep the call order, error behavior and drop order in section 3. The trace tests in section 5 define them, so write those tests against a driver function they receive as an argument.

**Revisit when** a real payload is rejected at 128, or a supported platform exceeds the stack budget in section 5. Do not raise the constant without repeating the stack measurement. [Appendix A](#appendix-a-iterative-driver) has the tested design.

## 5. Acceptance tests

Use small local fixtures, never a VMware checkout. Exercise both successful values and the observable calls on failure.

| Location | Tests | Features |
|---|---|---|
| `#[cfg(test)]` in `transcode.rs` | 1-3, depth boundaries in 6 | none; handwritten impls and miniserde built-ins |
| Same module, gated | derived cases in 1-3; 5 | `macros` |
| `midiserde/tests/transcode_sdk.rs` | 4, derived types and an adapter | `macros`, `base64` |
| `codegen-tests/offline/app-next/tests/transcode.rs` | 4, generated base and child | none in the runtime |
| `codegen-tests/interop/src/lib.rs` | 4, generated with derived types | `macros`, already enabled |
| `midiserde/tests/transcode_stack.rs` | stack budget in 6 | none |

Declare `required-features` for `transcode_sdk`. Most existing integration tests need `macros`, so a plain `cargo test --no-default-features` does not compile; name the targets instead.

1. **API and scalars:** type inference, turbofish and trait-object sources; null versus `Some`, booleans, borrowed/owned strings with Unicode and escapes, positive signed → unsigned, `i64::MIN`, `u64::MAX`, overflow rejection, `-0.0` by bits and non-finite float events. Use a custom visitor to observe event kinds directly.
2. **Containers:** nested and empty maps/sequences, ignored nested data followed by a recognized member, final captured member and missing required fields. Use an instrumented custom map emitting `z, a, z` to prove order and duplicate delivery, plus a rejecting target. Test a producer reusing scratch storage between `next()` calls. With `macros`, add field defaults and a base whose flattened map repeats a declared key.
3. **Failure and cleanup:** use one fixed fixture, `{"a": [1, "x"], "b": {}, "c": [], "d": {"e": null}}`, from an instrumented source into an instrumented target that log every call and drop.
   - Check in the expected log of a successful run as a literal list. Write it from the rules in section 3, not by copying the driver's output.
   - Rerun once per fallible target call with an error injected there, then once per source and target call with a panic. The log must match the successful one up to that call, followed only by drops of the open containers: innermost first, and target before source within each.
   - Cover depth rejection by passing smaller budgets to the driver: no call to the target for the rejected container, then the same drop order.
   - Include success without a root and failure after writing a root. Neither may return a partial value.
   - Reuse the fixture and logs unchanged for any replacement driver.
4. **SDK-shaped fixture:** base and child, a known tag, unknown tag, missing/wrong-typed child field, nested future data and child → base → child. Check that the caller rejects a mismatched tag even when structurally compatible. Verify the original remains usable. Run it in three places:
   - **Derived only**, in `transcode_sdk`.
   - **Generated only**, in `offline/app-next`. Add `job-sdk` as a dev-dependency beside `job-sdk-next`. Both export `Job`, so import them as `MondayJob` (`job_sdk`) and `FridayJob` (`job_sdk_next`). The older `Job` captures `retry` in `extra`; the newer `Job` declares it as a typed field. Convert both ways, and also convert captured extras that bring the total depth to 128 and 129.
   - **Mixed**, in `interop`, which already has the generated `Job`, the derive macros and a derived `PausedJob` with a required `retry`. Convert `Job` → `PausedJob` → `Job`, including a missing and a wrong-typed `retry`. For the duplicate case, add a derived source with a flattened map that repeats `jobId`: converting it to `Job` must fail through `transcode` and text, and succeed through the tree.

   The generated `Job` types have no `PartialEq`. Compare fields or `json::to_string` output; do not change the generated types for the tests.
5. **Differential tests:** an `arbtest` property test over `json::Value` trees with depth at most 128. Value objects have unique keys, so compare `json::to_string` of `transcode::<Value>` with that of the source; `Value` has no `PartialEq`. Bias some cases towards depths 126-128. Compare typed outputs for the fixtures in test 4 against tree and text, using `BTreeMap`, finite floats and unique keys. Keep explicit counterexamples for depth, duplicates, key order, non-finite floats and a finite float the text path changes. If a miniserde update fixes that float, update the test and the docs.
6. **Depth and stack:** test a scalar at depth 0, then sequences, maps and alternating containers at 1, 127, 128 and 129. Add wide shallow inputs, an over-deep ignored value and an error at depth 128. The stack budget has its own harness below.

### Stack budget

**Budget: 192 KiB used at depth 128**, which leaves a quarter of a 256 KiB thread. The prototype used 135 KiB in debug.

1. The test re-executes `std::env::current_exe()` with an environment flag and a filter for itself, and asserts the child's exit status. An overflow then kills only the child.
2. The child spawns a thread with `stack_size(256 * 1024)`. That thread only calls `transcode` and returns. The libtest and process setup run on other stacks.
3. The source is a lazy producer that emits 128 nested containers without holding a nested value. The target ignores everything, so its `Drop` does not recurse.
4. Record the address of a local at the top of the thread closure and in the leaf's `begin()`. Stacks grow down on every target in the test matrix, so the bytes used are **the closure local's address minus the leaf local's address**. Compute it with `checked_sub` and fail on `None`, so a reversed subtraction cannot pass. Pass both locals through `black_box`. Casting a reference to a pointer and then to `usize` is safe code, so this needs neither `unsafe` nor Miri.
5. Depth 128 must succeed within the budget. Depth 129 must return an error. Print the measured bytes.

Assert the bytes, not just survival: platforms round stack sizes up, and the prototype survived a nominal 128 KiB thread while using more than that. Run it in debug on Linux, macOS and Windows through the existing test matrix, and in release on Linux. Start the file with `#![cfg(not(target_arch = "wasm32"))]`: that target has no threads here and is check-only. If any platform exceeds the budget, stop and revise the limit or the driver.

No Miri job is needed: the driver and its tests contain no `unsafe`.

## 6. Measurement and handoff

The measurements decide whether this ships. Compare three complete conversions of the **same prebuilt source into the same target**:

1. **Text:** `json::to_string` → `json::from_str`
2. **Tree:** `to_value` → `from_value`
3. **Direct:** `transcode`

Use four fixtures: a small flat DTO, a base error with nested extras converted to a typed child, a 1,000-entry `BTreeMap<String, String>` and a `Vec` of 1,000 objects. Derived types are enough; `HashMap` would make counts depend on hashing. For the base error, also report `from_value` on only the captured member as a reference; it produces less than the full child, so do not rank it with the others. Validate outputs outside the timed loop, using floats that survive the text path. Include construction and disposal of intermediates; consume and drop results consistently. Keep input parsing, fixture creation and discriminator selection out of all measurements.

**Latency:** add a Criterion bench, `midiserde/benches/transcode.rs`, with a `[[bench]]` entry in `midiserde/Cargo.toml`: `name = "transcode"`, `harness = false`, `required-features = ["macros"]`. Use `black_box` on input and output and report confidence intervals. No allocation counting in this binary.

**Allocations:** extend the [allocation harness](../codegen-tests/alloc/README.md) with the same fixtures. Report operations and requested bytes as it does now, plus peak live bytes:

- Keep a signed live-byte counter (`AtomicI64`). `alloc` adds the layout size and `dealloc` subtracts it. No pointer table is needed, because `dealloc` receives the layout.
- Count `realloc` as the new block added, the peak sampled, then the old block removed. This is the upper bound where the block moves. Do not check whether it moved, because that depends on allocator state and would make the count unstable.
- Build the source, run warm-up conversions, then reset the live and peak counters to zero. Run **one** conversion and read the peak before dropping the result. The source is therefore excluded and the result included. Repeat three times and require identical values, as `stable` does.
- Memory allocated before the reset must not be freed or resized during the window, because that would understate the peak. Assert that the counter never goes below zero, and that it is **exactly zero after the result is dropped**. The second check is needed because a small early free can be hidden while other allocations are live. Either failure makes the measurement invalid; do not clamp or ignore it.

The prototype also passed the peak criterion on all four fixtures when `realloc` was counted as growing in place, so the choice of model does not decide the outcome.

The harness panics on a case missing from `baseline.json`, so add those entries in the same commit. Hard assertions apply **only** to the new transcode cases. Existing cases keep printing deltas.

**Ship criteria**

- On every fixture, `transcode` needs no more allocation operations, requested bytes or peak bytes than either other path. Assert this in the harness.
- On every fixture, `transcode` is faster than both other paths in the recorded release run. Do not put a timing threshold in CI.

If a criterion fails, there are three allowed outcomes:

1. Fix a demonstrated bug in the measurement or the driver, and rerun every fixture.
2. Ask the maintainer to approve an exception for that fixture, with its numbers published in the docs.
3. Do not publish.

Do not change a fixture, drop a metric or loosen an assertion to make it pass.

### Prototype results

A throwaway prototype of both drivers, release build on one Apple Silicon Mac, best of 60 batches. Treat these as expectations to confirm, not published numbers.

| Fixture | Path | Time | Allocations | Requested bytes | Peak bytes |
|---|---|---:|---:|---:|---:|
| Flat DTO | text | 212 ns | 9 | 470 | 302 |
| | tree | 152 ns | 9 | 745 | 729 |
| | **direct** | **54 ns** | **3** | **94** | **94** |
| Base → child | text | 4.48 µs | 158 | 19,223 | 14,302 |
| | tree | 5.07 µs | 236 | 30,987 | 25,835 |
| | **direct** | **3.28 µs** | **148** | **16,927** | **13,222** |
| String map | text | 114.6 µs | 3,184 | 192,978 | 151,050 |
| | tree | 155.1 µs | 4,336 | 250,932 | 250,860 |
| | **direct** | **88.2 µs** | **3,169** | **127,194** | **118,194** |
| Object array | text | 146.7 µs | 3,027 | 325,418 | 143,498 |
| | tree | 183.2 µs | 10,020 | 1,040,396 | 763,460 |
| | **direct** | **55.8 µs** | **3,011** | **194,098** | **77,818** |

Direct was 1.3-3.9x faster than text and 1.5-3.3x faster than the tree. The recorded implementation results below replace these numbers for publication.

### Recorded results

The tree rows predate 0.2.0, where `to_value` became `transcode::<Value>`. It is now about 30% slower and allocates more (`codegen-tests/alloc/baseline.json` has the new counts), so the ratios against tree below are slightly low. The text and direct paths did not change.

Release run of commit `baa65e1` on an otherwise idle Apple M5 (`aarch64-apple-darwin`) on AC power, rustc 1.100.1 (20ddd0171 2026-11-25). Criterion 0.8, default settings, 100 samples; the second of two consecutive runs, which had the tighter intervals. Times below are Criterion's point estimates, with their 95% confidence intervals. Direct conversion was faster than both other paths on every fixture, and used no more allocation operations, requested bytes, or peak live bytes.

Fixture sizes are `json::to_string` of the prebuilt source: flat DTO 35 bytes, base error 528 bytes with 11 captured extras, 1,000-entry string map 16,001 bytes, 1,000-object array 35,281 bytes. The base error keeps eight nested extras besides `hint` and `nested`.

| Fixture | Path | Time | 95% CI | Allocations | Requested bytes | Peak bytes |
|---|---|---:|---|---:|---:|---:|
| Flat DTO | text | 176.66 ns | 176.48–176.86 ns | 9 | 451 | 283 |
| | tree | 134.40 ns | 133.95–134.94 ns | 8 | 719 | 703 |
| | **direct** | **44.144 ns** | **44.071–44.215 ns** | **3** | **75** | **75** |
| Base → child | text | 4.5783 µs | 4.5760–4.5805 µs | 166 | 20,377 | 14,830 |
| | tree | 5.2879 µs | 5.2786–5.3040 µs | 249 | 34,541 | 28,989 |
| | **direct** | **3.2625 µs** | **3.2603–3.2646 µs** | **156** | **18,081** | **13,750** |
| | member | 12.010 ns | 11.995–12.027 ns | 1 | 3 | 3 |
| String map | text | 112.95 µs | 112.70–113.23 µs | 3,183 | 141,320 | 119,776 |
| | tree | 167.22 µs | 167.01–167.44 µs | 4,336 | 221,152 | 221,080 |
| | **direct** | **92.036 µs** | **91.859–92.228 µs** | **3,169** | **108,304** | **103,304** |
| Object array | text | 102.86 µs | 102.75–103.01 µs | 3,027 | 289,058 | 129,150 |
| | tree | 155.15 µs | 155.03–155.27 µs | 9,020 | 995,036 | 740,112 |
| | **direct** | **47.254 µs** | **47.196–47.312 µs** | **3,011** | **157,738** | **63,470** |

Criterion times each path in a separate window, so background load can distort a ratio between paths. During earlier runs on a busy machine, the string map's direct path once measured slower than text. A paired run checks the ratios: text, direct and tree batches back to back, 1,000 rounds in alternating order, with a ratio taken within each round. The paired columns show the range of medians over three such runs on the same idle machine. Direct won at least 98.9% of rounds against either path on every fixture. The paired program was a throwaway and is not in the repository.

| Fixture | vs text, Criterion | vs text, paired | vs tree, Criterion | vs tree, paired |
|---|---:|---:|---:|---:|
| Flat DTO | 4.00× | 3.90–4.24× | 3.04× | 2.92–3.11× |
| Base → child | 1.40× | 1.35–1.41× | 1.62× | 1.57–1.63× |
| String map | 1.23× | 1.15–1.21× | 1.82× | 1.74–1.80× |
| Object array | 2.18× | 1.98–2.19× | 3.28× | 3.06–3.28× |

Publish rounded figures: the string map gained least over text, about 1.2×, and base → child gained about 1.4×.

Debug stack use at depth 128 was 94,448 bytes on a 256 KiB thread. Release stack use at the same depth was 22,584 bytes.

### Implementation order

Work on one branch and review each step before starting the next. Nothing merges until step 4 passes.

1. **Driver and protocol tests:** `transcode.rs`, the crate-root export, tests 1-3, the depth boundaries and the stack budget. The export comes first because benches and fixture crates can only call public items. Add rustdoc with the function, but no README or guide text yet.
2. **Integration:** tests 4 and 5.
3. **Measurement:** the bench, harness cases, baseline and recorded results. Apply the ship criteria.
4. **Publish:** the [usage guide](../docs/src/guide.md) and README sections beside `to_value`/`from_value`, both `CHANGELOG.md` and `docs/src/changelog.md`, and the CI wiring below.

Add these to `scripts/check.sh` and CI:

```sh
cargo test -p midiserde --no-default-features --lib --test transcode_stack
cargo test -p midiserde --no-default-features --release --test transcode_stack
cargo bench -p midiserde --bench transcode --no-run
```

In CI, put all three in the Linux job `feature combinations`, as a step named `Transcode without default features`. That step is the only release run of `transcode_stack`; the `test` matrix covers debug on Linux, macOS and Windows.

The existing macOS allocation job picks up the new harness cases, and the existing feature jobs cover the rest of the `midiserde` crate. The CI job `codegen fixtures` already runs the two fixture crates, but `scripts/check.sh` does not, so add them there:

```sh
cargo test --manifest-path codegen-tests/offline/app-next/Cargo.toml
cargo test --manifest-path codegen-tests/interop/Cargo.toml
```

Commit the `app-next` lockfile change with its new dev-dependency. The weekly package rehearsal builds a `default-features = false` consumer from `codegen-tests/build-script/src/lib.rs`; add one `transcode` call and test there, so the packaged API is proven without macros.

Record toolchain, target, profile, fixture sizes and stack bytes with the results. Before release, verify workspace tests, adapter feature tests, the `wasm32` check and existing generated fixtures. Existing SDKs may adopt the function later without regenerating their types.

## Appendix A: iterative driver

Not part of v1. This records the design that was prototyped, for use if section 4's revisit conditions are met.

```rust
enum Frame<'a> {
    // Target first: fields drop in order, matching the recursive driver.
    Seq(Box<dyn de::Seq + 'a>, Box<dyn ser::Seq + 'a>),
    Map(Box<dyn de::Map + 'a>, Box<dyn ser::Map + 'a>),
}
```

Keep one `Vec<Frame>` plus the current fragment and visitor. For a container, check `stack.len()`, open the target and push the frame. Then look at the last frame: take its next child, or call `finish()` and pop.

Rules the prototype depended on:

- **Extend only two lifetimes:** the source child from `next()` and the visitor from `element()` or `key()`. Both stay valid because their frame remains on the stack, untouched, until that child is complete. Reuse `json_stream`'s `extend_lifetime!`.
- **Push before borrowing.** Put the boxes in the stack first, then call them through `last_mut()`. Moving a `Box` after borrowing from it invalidates the borrow. With this order plain `Box` is enough; miniserde's private `NonuniqueBox` is not needed.
- **Pop newest first on every exit.** A plain `Vec` drops parents before children, which is a use-after-free. Use a guard that keeps popping if a drop panics, as `SerializerCore` does in [`json_stream`](../midiserde/src/json_stream/ser.rs). Declare the stack before the current fragment so the fragment drops first.

Evidence: on a larger fixture than section 5's, the prototype matched the recursive driver's call and drop trace for an error or panic injected at each of 223 steps. Miri passed under Stacked Borrows and Tree Borrows, sampling every fifth step. Miri also rejected two deliberately broken versions: parents dropped first, and the source advanced while a child was live.

Before adopting it, keep the recursive driver as a test-only oracle, add the module to the Miri job and `scripts/check.sh` under both models, repeat the section 6 measurements and choose the new limit. A higher limit also exposes more targets to stack overflow in their own recursive `Drop`.
