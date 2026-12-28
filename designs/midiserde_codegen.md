# midiserde_codegen: generate once, ship the Rust

**Proposed amendment:** [Make `midiserde::codegen` the recommended entry point](midiserde_codegen_facade.md) revises the quick start, feature policy, tests and release order below.

**Decision proposed for the first standalone release.** Give Rust code generators a library that writes `miniserde::Serialize` and `miniserde::Deserialize` implementations for types they already generate. Make the implementation behind Midiserde's derives callable from ordinary Rust. The deliverable is a Rust library, two working examples and a tested contract for the generated source. It is not a new parser or a generator for one particular schema format.

**Scope and precedence.** This is the implementation spec for `midiserde_codegen` 0.1. It supersedes conflicting sketches in the [bindings report](reports/Midiserde%20for%20generated%20JSON%20bindings.md) and [host research](research_notes/Midiserde%20for%20generated%20JSON%20bindings/derive_codegen.md). One target: **Midiserde**. No profile selector, separate protocol path setting, `.nullable()`, `Duplicates`, `Tag`, detached field builders or exact core pin. Derive compatibility is a lowering rule, not another runtime. The public builder and protocol facade are proposed; the [hand-written reference](codegen-reference/reference.rs) runs today.

**Release test:** from a clean checkout of this repository alone, generate an SDK, take the generator away, and use the SDK to read a response from a newer service. Publish only when that works. No other repository, vendor specification, service, account or network fixture participates in the test.

## 1. The pitch

### Thirty seconds on the README

> **Your generator already knows the fields. Let it write the JSON code, too.**
>
> `midiserde_codegen` takes the Rust names, JSON keys and field rules you already have. It gives you ordinary Rust implementations you can inspect, check in or include from `build.rs`. Keep an unknown enum value, preserve fields added by a newer server, and decide exactly what an absent field means. Your users call `json::from_str` and `json::to_string` as usual. They don't need your schema compiler.

**Short crate description:** Generate JSON implementations for Rust types from a build script or an offline code generator.

**Who benefits first?** Authors of generated API clients, event libraries and configuration bindings. The generator author gets a typed builder and diagnostics against the source model. The SDK maintainer gets reviewable Rust and regeneration checks. The application author gets the same types and calls as with handwritten bindings.

**Why this belongs in Midiserde.** Today, someone with a schema model can print derive attributes, implement miniserde's visitors and iterators by hand, or maintain templates for all the edge cases. Printing derives is an excellent choice for straightforward models. The difference here is control over **when** generation happens and **where** failures appear. A generator can reject two fields claiming the same wire name while it still knows both schema locations. It can emit an open string enum and a strict request body without teaching its templates about lifetimes or visitor slots. It can hand the resulting Rust to thousands of downstream builds.

The SDK needs one direct JSON dependency: `midiserde` with defaults disabled. Turn on adapters, derives or streaming only when needed. Generated and handwritten types use the same miniserde traits and can nest inside each other. There is no new runtime model registry or document-wide `Value` conversion on the normal path.

**When not to use it:** if you handwrite a dozen types, keep `#[derive]`. If you need Serde's format ecosystem, this is not a replacement. If you only need to print `#[derive]`, measure before adding a generator dependency. The phf_codegen inspiration is the *builder that returns printable Rust*, not a requirement to generate perfect hash tables.

## 2. The demo: a client shipped on Monday, a server changed on Friday

Build a tiny fictional job queue. Monday's SDK knows `queued` and `done`. Friday the server adds `paused` and a `retry` object. **Run the original compiled client against Friday's JSON, without regenerating it.**

```json
{"jobId":42,"state":"paused","retry":{"afterSeconds":30}}
```

The application should still get a typed ID, see the exact new state, and be able to inspect the new payload. It can change a known field and write the object back without losing the future data. This is a local round-trip demonstration, not a recommendation to echo arbitrary response fields in requests.

```rust
let mut job: Job = midiserde::json::from_str(FRIDAY)?;
assert_eq!(job.id, 42);
assert!(matches!(&job.state, State::Other(s) if s == "paused"));
let retry: Retry = midiserde::from_value(&job.extra["retry"])?;
assert_eq!(retry.after_seconds, 30);
job.note = Some("waiting".into());
let encoded = midiserde::json::to_string(&job);
```

`Retry` is an application-owned type with wire key `afterSeconds`. Compile the SDK before introducing `Retry` in the consumer. First run a consumer that only preserves the unknown data; then show this typed interpretation as a separate application change. No second parse of JSON text and no dependency from SDK to application. Only the captured member is replayed. The consumer test must inspect the emitted `jobId`, `state`, `note` and nested `retry`, not just assert that serialization succeeds.

Expected direct `json::to_string(&job)` after editing `note`:

```json
{"jobId":42,"state":"paused","note":"waiting","retry":{"afterSeconds":30}}
```

**What if the application needs a more specific type for the whole response?** After matching the string `"paused"` in `State::Other`, try `let paused: PausedJob = midiserde::from_value(&midiserde::to_value(&job)?)?;`. This uses [existing value conversion](../midiserde_examples/examples/two_stage.rs), not a new cast API. It allocates a tree and replays the *serialized view* of `Job`. A required `retry` must still be present in that view. If distinguishing absent from explicit null matters, retain the original `Value` and replay that instead.

Then change the generator's input to add the known variant `Paused` and a typed `retry` field. Regenerate, review the diff, and rerun Friday's fixture. Now the value is `State::Paused` and `retry` is no longer in `extra`. Include a Saturday payload with another new state to prove the fallback still works. Demonstrate a third edit that maps two fields to `jobId`: generation must fail before a broken SDK is written.

This is the launch story. A 1,000-type benchmark is supporting evidence, not the first thing someone needs to understand.

## 3. Developer experience

Everything in this section is **proposed API**, not available in the current `0.1.3` source tree. Make the final examples compile in CI and take documentation snippets from them. Do not ship these version placeholders.

### Start with the simplest possible build script

The application owns `struct Row { id: u64, note: Option<String> }`. There are no derives on `Row`. The runtime version below assumes `0.2.0` is the first release with `protocol`; substitute the actual minimum before publishing. A plain `"0.1"` would also allow older versions missing that module.

```toml
[dependencies]
midiserde = { version = "0.2.0", default-features = false }

[build-dependencies]
midiserde_codegen = "0.1"
```

```rust
// build.rs
use midiserde_codegen::{Field, Object};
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

This deliberately shows the type twice to explain the boundary. In production, traverse the resolved fields **once** to write declarations and populate the builder from the same data. Register each external schema and configuration file with `cargo:rerun-if-changed`. Generate into `OUT_DIR`, never into the source tree from `build.rs`.

### Use the same API in an offline generator

The generator binary takes `midiserde_codegen` as a normal dependency. It owns schema parsing, Rust names, declarations, visibility, docs, modules and file layout. Generated impls arrive formatted. The SDK takes only `midiserde` with `default-features = false`. It has **no build script or generator dependency**. These are the descriptors the job generator should produce:

```rust
use midiserde_codegen::{Field, Object, StringEnum, Unknown, UnknownFields};

let states = StringEnum::new("State")
    .variant("Queued", "queued")
    .variant("Done", "done")
    .unknown(Unknown::StringVariant("Other".into()))
    .build()?;

let jobs = Object::new("Job")
    .field(Field::required("id", "u64").rename("jobId"))
    .field(Field::required("state", "State"))
    .field(Field::optional("note", "String").null_as_none().omit_none())
    .unknown_fields(UnknownFields::Capture("extra".into()))
    .build()?;

let mut output = Vec::new();
states.write_to(&mut output)?;
output.push(b'\n'); // one blank line between complete Generated blocks
jobs.write_to(&mut output)?;
```

The caller's resolved model owns `fallback: Option<String>` and `capture: Option<String>`. From those **same names**, write the declaration and configure the builder. Here the variants are `Queued`, `Done`, `Other(String)` and the additional member is `extra: BTreeMap<String, midiserde::json::Value>`. Pass `extra` once via `Capture`, not also via `.field(...)`. The library returns impls only, not a second declaration model. Include the Rust items exactly once in the type's own module, using its short name; private fields work. Do not attach another derive for the same trait. Wrap foreign types locally.

The generator validates all descriptors and writes temporary output before replacing any checked-in file. On unchanged inputs, do not rewrite identical files. A `--check` mode on the example generator compares the complete file set and contents without writing. A command-line interface is **not** required in the public library.

### What good errors look like

Pass the model name and optional source location into the builder and each field (`.origin(...)`). For example, a `Direction::Deserialize` model with two fields mapped to `jobId` should point to both schema locations:

```text
MCG001: Job cannot deserialize key "jobId" into two fields
  jobs.model:8   id          reads "jobId"
  jobs.model:11  legacy_id   also reads "jobId"
  give the fields distinct input names or remove the duplicate
```

`build()` aggregates independent model errors without panicking. I/O failures stay separate. Rustc decides name resolution, field existence, visibility, trait bounds and adapter signatures. Runtime JSON errors remain miniserde errors. A generation diagnostic does not identify a bad byte in a future JSON document.

## 4. First release contract

### 4.1 Public API

Signature inventory, not a Rust source file. Everything listed is public at the crate root. Builders and leaves own their inputs; text parameters below accept `impl Into<String>`. Types without listed fields are opaque. No `syn` or compiler token types cross this boundary.

```rust
enum Direction { Both, Serialize, Deserialize }
enum UnknownFields { Ignore, Reject, Capture(String) }
enum Unknown { Reject, StringVariant(String) }

// On both Object and StringEnum:
fn new(name: impl Into<String>) -> Self;
fn origin(&mut self, origin: Origin) -> &mut Self;
fn crate_path(&mut self, path: impl Into<String>) -> &mut Self;
fn direction(&mut self, direction: Direction) -> &mut Self;
fn build(&self) -> Result<Generated, Diagnostics>;

// Object only:
fn field(&mut self, field: Field) -> &mut Self;
fn unknown_fields(&mut self, policy: UnknownFields) -> &mut Self;
fn unknown_fields_at(&mut self, policy: UnknownFields, origin: Origin) -> &mut Self;

// StringEnum only:
fn variant(&mut self, name: impl Into<String>, wire: impl Into<String>) -> &mut Self;
fn variant_at(&mut self, name: impl Into<String>, wire: impl Into<String>, origin: Origin) -> &mut Self;
fn unknown(&mut self, policy: Unknown) -> &mut Self;
fn unknown_at(&mut self, policy: Unknown, origin: Origin) -> &mut Self;

// Field:
fn required(name: impl Into<String>, ty: impl Into<String>) -> Self;
fn optional(name: impl Into<String>, inner: impl Into<String>) -> Self;
fn origin(self, origin: Origin) -> Self;
fn rename(self, wire: impl Into<String>) -> Self;
fn with(self, module: impl Into<String>) -> Self;
fn null_as_none(self) -> Self;
fn omit_none(self) -> Self;

// Generated: Display + Debug
fn as_str(&self) -> &str;
fn write_to(&self, out: &mut impl std::io::Write) -> std::io::Result<()>;
```

`field` and `variant[_at]` append in order. Configuration setters replace the previous value; flags are idempotent. Each `unknown*` policy setter replaces the previous policy **and** its origin, so there is at most one capture or fallback. Validate the final model at `build()`, which is repeatable and does not consume it. Defaults: `Both`, `::midiserde`, `Ignore` for object extras, `Reject` for enum strings. An empty named struct is valid. Require at least one known unit variant for `StringEnum`.

### 4.2 One runtime dependency

Add this public, unconditional surface to `midiserde`, alongside its existing root traits, `json` and value helpers:

```rust
pub mod protocol {
    pub use miniserde::{de, ser, make_place, Error, Result};
}
```

Both frontends use the same trait identities. Emit `::midiserde::{Serialize, Deserialize}` for traits, `::midiserde::protocol::…` for low-level APIs and `::midiserde::json::Value` for capture. Re-export the original macro; its `$crate` resolves upstream. `.crate_path("::midi")` changes **only library-supplied paths**, including traits, protocol and capture values. Preserve caller-supplied field type and `.with(...)` paths; a renamed adapter must be supplied as `.with("::midi::with::base64")`. Keep derives' current ability to use a local `midiserde` binding (including `extern crate self as midiserde`); migrate bounds and fallback expansions too. No target feature for generation. Adapters and streaming retain their existing target features and bounds.

### 4.3 Presence, adapters and direction

`T` below means the **entire** type argument passed to the field constructor. Never recognize `Option` by spelling. Generated SDKs never call `Deserialize::default()`.

- `required(name, T)`: Rust field `T`, initially empty slot `Option<T>`. Missing is an error. Drive the supplied type or adapter on every present value, including null. Write the field unconditionally. For `T = Option<U>` or an alias, `null` produces `Some(None)` in the slot; that is a present value.
- `optional(name, T)`: Rust field `Option<T>`. Missing becomes `None`. By default drive `T` even on null: `String` rejects it, `Value` yields `Some(Value::Null)`. `.null_as_none()` instead consumes null as `None` **before** invoking the inner visitor. It does not suppress errors for non-null values. `optional(name, "Option<U>")` without null collapse preserves missing, null and concrete values as three states; use `.omit_none()` to preserve them on write.
- On output `Some(t)` writes `t`; `None` writes null unless `.omit_none()` skips the entry. **The default optional policy can be asymmetric:** a missing `String` writes null and a subsequent strict read rejects it. Choose `.omit_none()` for strict non-null optional members (`Row`), `.null_as_none()` for accepting explicit null, or both (`Job`). No implicit change to either direction.
- `.with("crate::codec")` is valid for either constructor. On read call `codec::begin(&mut Option<T>) -> &mut dyn protocol::de::Visitor`. On write call `codec::serialize(&T) -> protocol::ser::Fragment<'_>` via a wrapper retained in the map. For an optional member the adapter sees **inner `T`**, never the storage `Option<T>`. No adapter call for absence, collapsed null, omitted output or writing outer `None`. Without collapse the adapter decides whether null is valid. Require a successful adapter read to populate its slot; do not add a trait bound on `T` for a direction supplied by the adapter.
- All four combinations of the two flags work on optional fields, with or without `with`. On required fields either flag is `MCG007`, including when `T` is itself an option. `Direction` applies to the whole type. Accept valid policies for the inactive direction but generate no references, calls or bounds for it. For example, a write-only adapter need not define `begin`; `Reject` does nothing on write. There are no per-field directions, default factories or additional flag conflicts in 0.1.

**Slot algorithm.** Track presence separately from a possibly null result. Without an adapter an initially empty outer slot suffices when every successful read fills it. For optional collapse drive `Option<T>` into an outer slot, then flatten at construction (`Job`).

For required and non-collapsing optional adapters (`Packet.id` and `Packet.raw`), use `Option<Option<T>>` or an equivalent seen bit plus slot. In `Map::key`, reject an occupied outer slot; otherwise call `codec::begin(slot.insert(None))`. This reserves the key **before** the adapter runs. At `finish()`, `None` means absent (error only for required), `Some(None)` always fails, and `Some(Some(t))` supplies the value. Never flatten an optional adapter's slot: that would turn a broken read into absence. Without `.null_as_none()` even JSON null reaches the adapter; for `raw` the result is `Some(Value::Null)` in the final field. Test both shapes with an adapter that consumes the value but writes nothing: independently assert failure at the next duplicate key and at object end without a duplicate.

For `optional(...).with(...).null_as_none()` use the [adapter reference](codegen-reference/adapters.rs). The parent owns `Option<Seen<T>>`, where `Seen<T>` is `Null` or `Reading(Option<T>)`. The outer option is the presence bit; no self-referential state or temporary tree is needed.

1. `Map::key` rejects a second occurrence before returning another visitor. For the first key return a local `make_place!` visitor over this slot, not the adapter itself.
2. `null` stores `Some(Null)` without calling the adapter. For `boolean`, `string`, `negative`, `nonnegative`, `float`, `seq` and `map`, install `Some(Reading(None))` and forward the event to `codec::begin(inner)` exactly once. Return nested builders directly. Their output may only become available when **their** `finish()` runs.
3. At parent `finish()`, absence and `Null` yield field `None`; `Reading(Some(t))` yields `Some(t)`. `Reading(None)` fails without publishing the object. An invalid occurrence cannot be repaired by a duplicate.
4. On write keep wrappers in the map, not locals returned by `next()`. Skipping a field advances the step and continues scanning; `None` from `next()` ends the entire object. Test omitted fields before a present field, including long consecutive runs.

### 4.4 Wire behavior

1. **Known object keys.** Match decoded strings exactly. On the second occurrence, `Map::key` fails before handing out another visitor, including after a first null, empty string, zero or false. A bad first value fails immediately; a later valid one cannot repair it. Duplicate *descriptors* are generation errors (§4.6), distinct from duplicate JSON input.
2. **Unknown object keys.** `Ignore` consumes and validates JSON syntax, `Reject` errors at the key, `Capture(name)` collects one `BTreeMap<String, midiserde::json::Value>`. Buffer just the pending key and its `Value`; commit it before routing the next key and at `finish()`. Last valid occurrence wins for the same unknown key. Malformed JSON always fails, even if overwritten. The Rust capture name has no wire meaning: `"extra"` is captured like any other unknown unless independently mapped as a known wire name.
3. **Object output.** Emit known members in builder insertion order, skipping omitted fields, then capture entries in `BTreeMap` key order. Silently skip capture entries matching **any** declared wire key, even one omitted this time; never mutate the map. This order is contractual for the emitted map. Assert exact direct JSON on fixed fixtures, not preservation of input order, duplicate keys, numeric spelling, arbitrary nested map ordering or original bytes. `to_value` may reorder keys. `Generated::Display` prints Rust, not JSON.
4. **String enums.** Known wire strings map to unit variants; non-strings fail. Closed by default. `StringVariant("Other")` requires a distinct Rust variant `Other(String)`; unknown strings round-trip exactly as strings. Serialize the payload verbatim even if it equals a known spelling: `Other("queued")` writes `"queued"` and reads back as `Queued`. No runtime registry, validation panic or fallible serialization API.

### 4.5 Rust grammar, hygiene and formatting

- Targets, field names, capture names and variants are single Rust identifiers, including valid raw and Unicode identifiers. No qualified targets (`crate::Row`), generics on targets, `_`, `self`, `Self`, `super` or `crate` as names. Strip `r#` for identity checks and default field keys; preserve the raw spelling in Rust. Wire overrides are arbitrary strings, including empty strings; quote them as literals, never interpolate them into source or comments.
- Parse complete Rust fragments and accept only the supported forms. Field types: owned paths including primitives, aliases, leading `::`, `crate::`, `self::` or `super::`, with recursively supported type arguments on the final segment; tuples including `()` and parenthesized supported types. `Vec<Box<Node>>`, `Option<Box<Node>>`, `std::collections::BTreeMap<String, crate::Item>` are valid. Reject references (including `&str`), pointers, slices, `Self`, qualified projections, lifetime/const generic arguments, bindings, macros, `_`, `dyn`, `impl Trait`, `fn()` and trailing tokens. Generic targets and borrowed fields remain available through existing derives. Syntax acceptance cannot establish ownership, sizedness or trait support behind an alias.
- Accept fixed arrays `[T; N]` recursively for an unsuffixed decimal integer literal length, including `[u8; 0]` and `[[u8; 4]; 2]`. No named constants, arithmetic or expressions for lengths in 0.1 (`MCG005`). This permits native arrays without supporting arbitrary const expressions. Tuple syntax is independent of trait coverage: miniserde 0.1.46 directly supports `()` and pairs; other arities need an appropriate adapter or fail at rustc.
- `.crate_path` must be an absolute external crate path such as `::midiserde` or `::midi`; adapter paths may also be relative, `crate::`, `self::` or `super::`. Only plain module segments, no generic arguments, calls or trailing tokens. Reject `Self` segments. Rust fragments are trusted generator inputs, not a sandbox.
- Emit each helper family inside `const _: () = { ... };` in the target module, including `protocol::make_place!`. Use fresh indexed names disjoint from user identifiers and referenced path heads; qualify standard types, traits and constructors. No glob imports or new modules that change relative lookup. Test user names `Place`, `__Map`, `state`, `out`, `r#type` and multiple impls in one module.
- Only the **public host facade** depends on `prettyplease = "=0.3.0"` (compatible with `syn` 3). Parse emitted items as `syn::File`, then `prettyplease::unparse` once. Prepend a deterministic comment with generator version, minimum runtime and fixed policy labels. No timestamps, origins, host paths or arbitrary user text in the header. UTF-8, LF, one terminal newline. `as_str()`, plain `Display` and `write_to` produce identical bytes; `write_to` uses `write_all`. Pin the full regeneration dependency graph for byte comparisons. No rustfmt subprocess, file operations, Cargo directives or network in the library. Derives emit tokens directly and do not pay for `prettyplease`. Run rustfmt on handwritten code only; compare generated files with `--check`, not rustfmt.
- Each `Generated` is a complete block with its own header. `write_to` adds no separator. When assembling a fixture file, insert exactly one LF **between** blocks, giving one blank line between the previous item and the next header. Preserve every header and add no extra newline after the last block.

### 4.6 Diagnostics contract

```rust
struct Origin { pub source: String, pub location: String }
// Origin::new(source: impl Into<String>, location: impl Into<String>) -> Self
struct Site { pub name: String, pub origin: Option<Origin> }
struct Diagnostic {
    pub code: &'static str,
    pub model: String,
    pub direction: Direction,
    pub primary: Site,
    pub related: Option<Site>,
    pub message: String,
}
// Diagnostics: Debug + Display + std::error::Error
// Diagnostics::iter(&self) -> impl Iterator<Item = &Diagnostic>
```

`Origin` is cloneable, with an opaque location such as `"11"` or `"#/Job/properties/id"`; do not read files. Use item origin then model origin then none. For collisions the later descriptor is primary and the earliest claimant is related, even if either location is absent. For capture/fallback conflicts treat the declared regular field/variant as the first claimant. Use the selected direction (`Both` yields one diagnostic, not two). Report model issues first, regular entries in insertion order, then catch-all issues; sort ties by code. Skip checks that depend on failed parsing. Codes and structured meanings are stable within 0.1; wording and `Display` layout are not.

- `MCG001` — duplicate object wire key.
- `MCG002` — duplicate known enum wire string.
- `MCG003` — duplicate Rust field or variant name, including a capture/fallback collision.
- `MCG004` — invalid target, field, variant or catch-all identifier.
- `MCG005` — invalid or unsupported field type.
- `MCG006` — invalid runtime or adapter path.
- `MCG007` — optional-only flags on a required field (one diagnostic listing offending flags).
- `MCG008` — no known enum variants.
- `MCG009` — internal emitted-item parse failure; report as a generator bug, not bad schema input.

Every code needs a test. For `MCG009`, put the fallible `syn::parse2::<syn::File>` step in a private `render_items` function in `codegen/src/render.rs`. A colocated `#[cfg(test)]` unit test passes `quote! { impl }` directly: legal tokens, invalid Rust items. Assert `MCG009` and no output. This tests the real host rendering boundary without exposing token injection in the public API or changing the shared emitter. Name collisions, missing fields or wrong types in an independently written Rust declaration that cannot be inferred from the descriptors remain rustc errors.

**Boundary:** the runnable `Row` example is the first engineering checkpoint. The evolving `Job` SDK, diagnostics and independent consumer tests are the first **public** checkpoint. If a new feature delays those, ask whether it changes either demo.

### Follow-ups, not release dependencies

- Borrowed request models with declared lifetimes, generic targets and custom predicates, alternative input keys, default factories, flattened struct composition and typed catch-alls. Keep all existing derive capabilities during extraction even when the builder does not expose them yet.
- `ToTokens` output behind an optional host feature if a real caller needs it.
- Named detached builders, discriminator dispatch, bounded ordered replay, trait-object families and direct `transcode`. These are independent proposals with distinct semantics and benchmarks. No XML, OpenAPI parser, network client, PHF dependency or target-side schema interpreter.

## 5. Implementation plan inside this repository

### P0 — Freeze the existing contract

- [ ] Start from the [workspace](../Cargo.toml), [derive entry points](../derive/src/lib.rs), [serializer](../derive/src/ser.rs), [deserializer](../derive/src/de.rs) and [runtime traits](../midiserde/src/lib.rs). Record representative expansions as normalized internal test data, not as stable API. Cover generic and borrowed types, one-direction derives, flatten, adapters, skips, defaults, lint behavior and dummy impls after errors.
- [ ] Separate intentional compatibility quirks from new policy. Existing macro warnings must not become errors or disappear. Record the different handling of absent `Option<T>`, duplicates and skipped fields. Before adding a shared crate, freeze a small default-derive consumer, the pre-extraction revision and dependency graph, and the §7 timing and allocation baselines. Keep the harness runnable against both revisions.
- [ ] Use [the reference crate](codegen-reference/Cargo.toml) as an independent oracle. `cargo test --manifest-path designs/codegen-reference/Cargo.toml` runs [the demo](codegen-reference/reference.rs), [presence and rejection cases](codegen-reference/presence.rs) and [adapter cases](codegen-reference/adapters.rs). Add `--features derive-baseline` to compare current derive semantics. In P1 replace the local `protocol` shim and migrate derives, then remove this fixture's direct miniserde dependency. Reuse the **assertions**, not the implementation, against generated code. Do not infer expected results from the emitter.

**Exit:** current behavior is reproducible and the first failing public acceptance example is `Row`, not a 1,000-model build.

### P1 — Extract shared host emission without changing derive behavior

- [ ] Add `codegen-core/` (`midi-codegen-core`, normal publishable library) and `codegen/` (`midiserde_codegen`, normal public library) to the workspace. Keep `derive/` (`midi-internal`) a proc-macro crate. Use the existing `syn`, `quote` and `proc-macro2` stack in the host implementation. Neither new library depends on the target runtime in its normal dependencies.
- [ ] Land the §4.2 facade first. Move common bounds, slot planning, iterator/visitor generation and construction into core. Leave attribute parsing, source spans, warnings, lint forwarding and error recovery at the derive boundary. Lower into ordered write steps, read routes, typed slots and construction steps. Use **one emitter**. Differences come from explicit plan data, never Cargo features. Do not add a `codegen` feature to `midiserde`, change `full` or add a target build script.
- [ ] Replace the [derive's pointer cast](../derive/src/de.rs#L413) for structs and enums with a locally scoped `protocol::make_place!` and `Visitor for Place<Target<…>>`, retaining generic bounds and lifetimes. No handwritten unsafe in emitted code. The public upstream macro itself encapsulates an unsafe conversion; this is not a claim that dependencies contain no unsafe.
- [ ] Preserve **derive-only** slot initialization. Ordinary missing `Option<T>` yields `None`, including aliases, qualified paths and a generic `T` instantiated with `Option<U>`. Preserve today's precedence over an explicit default for those prefilled slots; skipped fields start at `Default::default()`, `with` fields start empty and the adapter sees the entire declared field type. Test the [existing initialization and fallback](../derive/src/de.rs#L103) before replacing it. Syntax matching cannot reproduce it for aliases and generics. Isolate the upstream hidden hook in `midiserde::__private::derive_default<T: Deserialize>() -> Option<T>` under a `#[doc(hidden)]` public module paired with the derive version. Delegate to `<T as Deserialize>::default()` and test against supported miniserde versions. Reject `__private` and `derive_default` in library-emitted portable paths; neither belongs in `protocol`.
- [ ] Preserve **derive** duplicate behavior: last successful direct value wins; an invalid occurrence aborts immediately. Keep warnings for duplicate attribute mappings, existing flatten routing and current adapter/default behavior. The public **builder** instead uses §4.4. Test both in one consumer so configuration cannot leak between them.
- [ ] Replace recursive `return self.next()` skips with an advancing loop or straight-line steps. Construct the ordinary map directly in `Serialize::begin`, sharing a private constructor with the compatibility impl. Only flattened entries call a child's `SerializeMapBuilder::create_ser_map`. **Still implement** `SerializeMapBuilder` and `FlattenDeserialize` for every previously eligible derived struct: a parent can flatten a child that has no flatten fields itself. Keep separate storage for each active flattened map and test borrows, order and omitted runs. Builder objects do not implement these extra flatten contracts in 0.1.

**Exit:** compare expansion diffs for review; they may change. On the same toolchain existing wire results and `trybuild` diagnostics (including warning spans) stay identical. Standalone derived consumers need no direct miniserde dependency. Defaults-off Midiserde gains no host dependency, derive-only builds pull no formatter. **Do not merge P1 without a passing §7.1 timing gate and the §7.2 allocation comparison.** Only a maintainer may waive a confirmed timing regression. The wider generator comparison waits for P2.

### P2 — Deliver the small builder and real target code

- [ ] Implement `Object`, direction, field policy, `Diagnostics` and `Generated`. Start with `Row`. Reuse P1 emission with explicit presence and duplicate handling. Finish once and publish only a fully constructed result. Retain adapter wrappers for the borrow that `Map::next` returns.
- [ ] Add `StringEnum` including open fallback, then unknown-field capture and the `Job` demo. Validate collisions in each direction and model/source origins. Known fields go directly to typed visitors. Do not materialize the full document merely because one member is unknown.
- [ ] Exercise both `Display` and `write_to` with adjacent objects, interrupted writes and a failing sink. Preserve deterministic boundaries between emitted items. Build, run and inspect the actual included source.

**Exit:** both generated examples compile with `midiserde` as their sole direct JSON dependency, macros disabled. Run the reference assertions against them. No hidden API paths, template copies or direct `::miniserde` references in the generated files.

### P3 — Demonstrate independent adoption

Keep tiny standalone fixture crates under `codegen-tests/` outside the root workspace's feature unification (own `[workspace]` or explicit exclusions). Run them explicitly in CI. Give each a manifest, tiny README and one command. The existing [examples crate](../midiserde_examples/Cargo.toml) enables many features; it is a useful showcase but cannot prove a minimal dependency contract.

- [ ] `build-script/`: the `Row` example, then a dependency-renamed variant. Change an external model input and prove regeneration without `cargo clean`. A no-op rebuild must not spuriously rewrite checked-in files.
- [ ] `offline/generator/`: one resolved Rust model drives declarations and impls. Target Monday's SDK at `offline/sdk/` and the upgraded SDK at `offline/sdk-next/`. Each has a handwritten `Cargo.toml` and `src/lib.rs`. The generator owns exactly **two files per SDK**, `src/generated/types.rs` (all declarations) and `src/generated/impls.rs` (all `Generated` blocks in declaration order, separated as in §4.5). The handwritten crate root contains `include!("generated/types.rs");` followed by `include!("generated/impls.rs");` in the same module, not `mod` declarations. Generate the declarations deterministically, without running rustfmt over either file. `--check` compares both `generated/` directories including missing, changed and stale files; never overwrite the handwritten shell. The invalid duplicate-key edit is a generator test against a previously good directory, not a third SDK.
- [ ] **Two applications for §2.** `offline/app/` depends on Monday's SDK and accepts JSON at runtime. Build once, then feed Monday and Friday payloads to the same binary. Run the same app tests against `sdk-next` with an explicit upgraded test module for Friday and Saturday. `interop/` is the second, richer application: retain Monday's SDK, add application-owned derived `Retry` and `PausedJob` for member and whole-object replay, a user adapter and both directions of nesting. Compare blocking and async output against `json::to_string`. Only this app enables macros; keep it out of the minimal dependency check. `build-script/` is a separate `Row` smoke fixture.
- [ ] **Interop order and narrowing tests.** Feed raw Friday JSON to `json::from_str::<Job>` twice, with `state` first and last. Check the typed state and captured `retry` **before** any conversion to `Value`, which sorts object keys. Then replay the captured member as `Retry` and the whole serialized `Job` as `PausedJob` with a required `retry: Retry`. Verify both reject `{"afterSeconds":"bad"}` as the retry payload. Separately take a valid job, remove `job.extra["retry"]` via `job.extra.remove("retry")`, and assert that whole-object replay now fails because the required member is missing.
- [ ] **Isolated rehearsal.** For each SDK version copy only its manifest and source as `sdk/` alongside a copy of `app/` under a fresh temporary root. Keep the app's relative `../sdk` dependency. Rewrite **only in the copies** every direct `midiserde` dependency to the canonical absolute path of this checkout's runtime crate, retaining feature settings. No `[patch]`, generator, schema, `build.rs`, pre-existing targets or reused `OUT_DIR`. Run from the copy with a fresh `CARGO_TARGET_DIR`. Use `cargo tree -e normal,build` and the resolved `cargo metadata` graph to verify the only local packages are the app, SDK and approved runtime. Exclude `midiserde_codegen`, `midi-codegen-core`, `midi-internal` and `prettyplease`. Upstream miniserde may still use `mini-internal`; do **not** advertise a proc-macro-free toolchain. Repeat with registry versions and **no** checkout paths after publication.

**Exit:** a reviewer can clone only Midiserde and run the quick start and the independent SDK test. No sibling repository or downloaded API description is needed. After dependencies are fetched, the fixtures pass with Cargo offline.

## 6. Test strategy and release gates

### Concrete assertions

1. **Generation errors:** exercise every §4.6 code, multiple independent errors, deterministic ordering, replacement setters, missing origins and both sides of a collision. Feed strings containing quotes, raw identifiers, Unicode, newlines and Rust-looking text. Arbitrary wire text must remain data. No partial replacement of a previously good file.
2. **Compilation:** include two generated files in one module and the same short type name in separate modules. Test dependency renames with explicit adapter paths, private fields, recursive `Option<Box<Node>>`, nested maps/vectors, zero-length and nested fixed arrays, pairs, an adapted triple and single-direction types lacking the opposite bound. Compile-fail fixtures cover nonexistent fields, incorrect adapter signatures and missing target features. Verify emitted source against `#![deny(warnings)]` and `#![forbid(unsafe_code)]` in a consumer that actually uses its types.
3. **Wire semantics:** run §4.3 across both constructors, every flag subset, both adapter modes and all three directions, including invalid combinations. Test aliases, nested `Option`, null, zero, false, empty string/array and bad types. Run §4.4 on raw JSON and directly drive `Map::key` after null to prove early rejection. Check known/bad-first/escaped duplicates, last unknown wins, final pending extra, literal `"extra"`, suppressed reserved keys (including omitted `note`), sorted extras and fallback normalization. Test closed, open and non-string enum inputs. A `Value` oracle alone erases order and duplicates.
4. **Parity and intentional differences:** run generated, derived and hand-checked fixtures over the same inputs. Compare to a dev-only Serde reference where policies agree. A differential test needs an explicit exception for each intentional difference; do not silently change derive behavior to make parity green. Seed randomized tests for field order, optional runs, nested collections, numeric boundaries and malformed inputs. Print the failing seed and keep minimized regressions.
5. **Integration:** `from_value`/`to_value` round trips, a handwritten `with` adapter and optional base64, `blocking` with very small reads, `stream` with owned `Send + 'static` input and sized/unsized bodies. Verify output bytes and errors. Do not promise zero allocation, preservation of input order or stack safety of recursive `Value` replay.
6. **Scale and teardown:** generate a struct with hundreds of adjacent omitted fields and a present tail, a wide enum, recursive children, and malformed nested values. Use a small-stack test for the iterator and counters for partial drops. Run focused generated-consumer tests under Miri for visitor, adapter and error/drop paths using the existing two aliasing models. Generate the files on the host before Miri; don't invoke Cargo recursively under the interpreter.

### CI work

Extend [CI](../.github/workflows/ci.yml), do not replace its existing jobs. It already covers three operating systems, feature isolation, wasm, per-feature Rust floors, `trybuild`, lint, documentation, dependency policy and streaming Miri checks. The existing Miri filters **do not** cover the new generated fixtures.

- **Every change:** existing workspace tests, host unit and compile tests, both standalone fixtures, regeneration diff, minimal/renamed consumer, a small synthetic schema and the §7.2 allocation harness on Linux; compare with the baseline locally on `aarch64-apple-darwin`. Run the public quick start on Linux, macOS and Windows. Test a native host generating code for `wasm32-unknown-unknown`; do not assume a build script is built for the target. Include an ordinary host-only offline generator.
- **Weekly and release:** larger seeded workloads, Miri, minimum and latest supported target dependencies, feature-unification test, previous generated output on the candidate runtime, candidate output on its documented minimum runtime, and clean package rehearsal. The root lockfile is ignored: resolve and record exact versions for comparisons; generate locks before using `--locked` in fresh fixtures.
- **Rust versions:** establish and test the host library's minimum separately from the generated source's minimum. Start by trying Rust 1.71 for the basic host stack; publish only the floor that passes a minimal fixture. Preserve the existing 1.78, 1.85 and 1.88 feature lanes. Do not use the dev dependency graph to infer a user's minimum.

Suggested commands once these crates and fixtures exist, from the repo root:

```sh
cargo test --workspace --all-features
cargo test -p midiserde --all-features --test compiletest
cargo test --manifest-path designs/codegen-reference/Cargo.toml
cargo test --manifest-path designs/codegen-reference/Cargo.toml --features derive-baseline
cargo test --manifest-path codegen-tests/build-script/Cargo.toml
cargo check --manifest-path codegen-tests/build-script/Cargo.toml --target wasm32-unknown-unknown
cargo run --manifest-path codegen-tests/offline/generator/Cargo.toml -- --check
cargo test --manifest-path codegen-tests/offline/app/Cargo.toml
cargo test --manifest-path codegen-tests/interop/Cargo.toml
cargo fmt --all --check
cargo clippy --workspace --all-features --all-targets -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --all-features --no-deps
cargo deny --all-features check
```

Also run the isolated copy-and-build test from P3: running the app *inside* the repository alone is insufficient. For **each** excluded fixture manifest, including both SDKs, run `cargo fmt --manifest-path <manifest> --check` on the handwritten module tree and `cargo clippy --manifest-path <manifest> --all-targets -- -D warnings`. Generated items must be Clippy-clean with no emitted `#[allow(clippy::...)]`. Since Clippy can suppress diagnostics inside macro expansions, also lint a temporary standalone SDK copy with the two `include!` calls replaced by their exact contents. Never apply rustfmt to that copy. Keep the existing [compile-test suite](../midiserde/tests/compiletest.rs) as the compatibility gate, not a test of the new builder's own diagnostics.

## 7. Performance gates and regression tracking

### 7.1 P1 merge gate: ordinary derive users

Compare the unchanged P0 consumer against the pre-extraction and candidate revisions. Measure **clean `cargo check`** and **clean `cargo build --release`** independently, each with a fresh target directory. Prefetch dependencies, run offline, keep common dependency versions fixed and record intentional graph changes. Use the same machine, toolchain, target, features, job count and flags. Alternate baseline and candidate, at least five paired runs per command. Retain raw times, medians and spread.

For each command compute `100 × (candidate median / baseline median − 1)` with no rounding before comparison. Never average the two commands together.

- **Pass:** both regressions are ≤10%, including exactly 10%.
- **Confirm:** if either exceeds 10%, repeat the paired batch under the same conditions. A breach of the same metric in both batches is reproducible. Conflicting results are inconclusive; resolve the noise and rerun the comparison. Retain both batches.
- **Block:** missing, incomparable or inconclusive measurements block P1. A reproducible regression over 10% on **either** command blocks P1 until fixed and remeasured or explicitly accepted by a maintainer. Record the affected metric, measurements, cause, trade-off and maintainer approval against the candidate revision. The implementing agent cannot grant its own exception. An exception does not waive measurement or correctness checks.

### 7.2 Allocation operations and requested bytes

Measure runtime heap traffic **per document**, separately for `json::to_string` and `json::from_str`. Start in P0 with derived plain, sparse/omitted and flattened objects, including a captured unknown member. Reuse the [flatten benchmark](../midiserde/benches/flatten_bench.rs) shapes with deterministic inputs. In P2 add generated equivalents and separate `Job` cases with and without future fields. Compare each implementation to its own baseline; compare across implementations only for equivalent policies.

- **Counters:** follow the [streaming example](../midiserde/examples/stream_throughput.rs) in a standalone, single-threaded release binary wrapping `System` via `GlobalAlloc`. Count `alloc`, `alloc_zeroed` and `realloc` once each. Add the requested layout size for the first two and the **full new size** for `realloc`, even in place. Never subtract deallocations. Report `alloc_ops/document` and `requested_bytes/document`; neither is retained memory, [peak live bytes](../midiserde/tests/support/tracking_alloc.rs) or RSS. Keep instrumentation out of the library, timing runs and parallel test harness.
- **Boundary:** construct inputs, validate results and warm up before taking snapshots. Measure a fixed batch of 1,000 identical operations with `black_box` on inputs and outputs; drop each result before the next operation. Include returned JSON buffers and decoded owned data, exclude fixture setup, cloning inputs, logging and report construction. Divide counter deltas by the batch size. Run three batches and require stable counts; flag variability as inconclusive. Check an empty loop reads zero and a controlled allocate/grow/free case verifies both counters.
- **Tracking:** retain machine-readable JSON reports as CI artifacts with revision, toolchain, target, allocator, profile, dependency versions, fixture identity, direction, iteration count and raw totals. Compare against P0 for extraction, then the merge base on the same runner for subsequent changes. Show absolute and percentage deltas for each metric and case. For a zero baseline show the absolute delta only. New cases establish a labeled baseline, never a synthetic zero. Never refresh the comparison baseline from the candidate to clear a regression.
- **Decision:** the P1 allocation report is mandatory. Flag **any** reproducible increase in either metric for review, even one extra allocation, and record its explanation. The 10% timing threshold does not apply to heap counts; an increase is a review signal, not an automatic merge veto. Missing or unstable results do not count as a completed comparison.

These counters observe the instrumented process, **not rustc**. If measuring the offline generator, report host allocations per generated model separately. Do not attribute compiler or proc-macro allocations to a JSON operation.

### 7.3 Broader comparison after P2

Do not claim a compile-time or size win merely because the output is pre-generated. Rust still parses, checks, compiles and links the implementations. A `build.rs` runs on a clean consumer build; an offline generator does not. The important comparison for codegen itself is **the same protocol with derives versus generated source**, not just Serde versus miniserde.

- Generate identical deterministic corpora of 10, 100, 1,000 and 5,000 types. Include narrow, wide, sparse, nested and enum-heavy shapes. Keep a portable common subset for comparison and a separate evolution workload for the `Job` features. Make representative types reachable in the final binary; report a leaf-only and an all-model consumer separately.
- Compare Midiserde derives, `midiserde_codegen` from `build.rs`, the same checked-in implementations and Serde derives with `serde_json`. Include a pre-extraction Midiserde baseline for ordinary users. Match null, omission, adapter and unknown-field policies. Run correctness checks before timing. Do not time a deserializer that silently ignored the data.
- Report offline generation time and peak memory separately from clean `cargo check`, clean release build, no-op rebuild, one-field edit and application-only edit. Record source bytes, stripped binary size, peak RSS, allocations and encode/decode throughput. Separate the cost of capturing future data from ordinary typed decode. Record compiler, dependency lock, target, jobs, hardware, profiles and commands. Use at least five interleaved runs with isolated build directories; publish medians and spread.
- **Decision rule:** semantic or packaging regressions block release. The P1 gate is defined only in §7.1–7.2. Only lead with performance if a measured advantage survives realistic workloads. If offline generation wins but `build.rs` loses, publish both and explain when to choose each. If neither wins, the reviewable artifact, schema diagnostics and explicit policies must stand on their own.

## 8. Release without a downstream SDK

### Version and compatibility contract

The inspected manifests are at `0.1.3`; that is not a registry availability check. Keep the streaming release independent. Start **both** `midi-codegen-core` and `midiserde_codegen` at `0.1.0`. Both frontends depend on core via `version = "0.1.0"` plus the relative path. Use the next coordinated runtime/derive version for the facade, preserving the runtime's [exact derive pin](../midiserde/Cargo.toml#L35). Check names and actual versions before release. The new public builder has its own semver contract.

The shared core is an implementation detail **but must be publishable**. Both host frontends need versioned registry dependencies as well as local paths. Keep a compatible internal API within one core minor and use compatible ranges with tested lower bounds; avoid two independent, conflicting exact pins on the same semver-compatible core. Bump its minor for incompatible changes. Test an older generator alongside newer derives in one dependency graph.

Document three contracts separately: builder API compatibility, the public target APIs used by generated source, and wire behavior. Byte-for-byte output stability applies to pinned regeneration only. A generator patch may change formatting; an omission, duplicate, mapping or fallback policy change requires explicit migration notes and wire tests. Keep a previous-release generated fixture from the second release onward.

### Rehearsal and publication

1. In a clean Midiserde-only checkout, run P0–P3, CI and the package tests. Check `cargo package -p <name> --list` for `midi-codegen-core`, `midi-internal`, `midiserde` and `midiserde_codegen`. Each needs its own correct metadata, README, license and versioned dependencies. Exclude development corpora, temporary SDKs and design notes. Verify no fixture or sibling path is required by a package.
2. Rehearse the **packaged** consumer, not only workspace path builds. Use a disposable local registry or vendored candidate packages for unpublished dependencies. A crates.io dry run of a dependent can fail until the prerequisite version is indexed. `--no-verify` is not evidence that the archive builds. Keep publication, tags and book deployment as explicit maintainer actions.
3. Recommended order: `midi-codegen-core` first; `midi-internal` then its exactly paired `midiserde`; `midiserde_codegen` last so the advertised runtime is already installable. Wait for each required version to resolve and run `cargo publish -p <name> --dry-run` before its real publication. If a step fails, stop before advertising the next one; do not depend on replacing an already published version.
4. In a fresh directory with no patches, use registry versions in the README quick start and run the generated SDK consumer again. Confirm docs.rs links, feature instructions, lock resolution and the absence of generator crates from the offline client. Only then tag the actual versions, publish the book and announce. A broken artifact needs a corrected patch release; preserve the last working generated source.

### Launch assets and adoption test

- Put the pitch and `Row` quick start in `codegen/README.md`. Add a short “Writing a generator?” entry in the [root README](../README.md). Offer a choice: handwritten derives, `build.rs`, or a checked-in SDK. Do not require a reader to learn about visitors or the internal crate.
- Add `docs/src/codegen.md` to [the book](../docs/src/SUMMARY.md). Pull examples from the compiled fixtures using mdBook includes. Add an article, **“What happens when the server ships first?”**, with Monday/Friday output, the regeneration diff, one diagnostic and the benchmark recipe. Build with `mdbook build docs -d ../target/book-check`; do not overwrite the `docs/book` deployment worktree.
- Update both changelogs and document the supported host/target versions. Give another Rust developer only the README. Ask them to add a renamed field, handle an unknown value and fix a deliberate duplicate-key error in a fresh project. Treat every undocumented import, feature, hidden path and extra tool as a DX defect.
- **Launch copy:** “Already generating Rust structs? Now you can generate the JSON implementations in the same pass. Check the Rust into your SDK or write it to `OUT_DIR`. Try the job-queue demo: ship the client, change the server, and see exactly what survives.”

## 9. Baseline versus proposed work

At `fdbb424`, `cargo test --locked --offline -p midiserde --test flatten --test value --test generics --test skip_serializing_if` passed **42 tests** (15 + 9 + 6 + 12) with the local lockfile. The separate [reference](codegen-reference/reference.rs) covers 17 hand-written cases (five demo, four presence/rejection, eight adapter) and three more with `derive-baseline`: missing alias/generic `Option`, last-valid duplicate behavior and flattening an ordinary child. The oracle fixes these wire outcomes; the full combination sweep and generation errors such as `MCG007` still require the builder in P2. Neither suite validates a working generator. The implementation phases and performance measurements are future work.

**First change to review:** freeze the existing derive behavior and compile the smallest `Row` consumer through an extracted emitter. **First thing to show the world:** an old SDK reading the next version's JSON. The larger [bindings research](reports/Midiserde%20for%20generated%20JSON%20bindings.md) is background, not a prerequisite or a release gate.
