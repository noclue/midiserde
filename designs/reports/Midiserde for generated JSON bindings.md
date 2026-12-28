# Let Midiserde generate complex JSON bindings

> **Research, not the 0.1 contract.** See the [standalone codegen spec](../midiserde_codegen.md) for the current design. Its single Midiserde target, protocol re-exports, field rules, derive migration and hosting/version choices supersede the alternatives below. The broader dispatch and integration ideas remain exploratory.

**Build `midiserde_codegen` as a host library that emits implementations of the existing miniserde traits.** Share the field and construction logic with Midiserde’s derives, and add a small opt-in target module for selecting an owned decoder by discriminator. Start with borrowed requests and ordinary objects; a new parser, a new trait hierarchy and a JSON tree per object are unnecessary. Let `vim_build` continue to decide which Rust types exist, which descendants survive pruning and how an object narrows to a VIM trait. This can replace much of the bespoke JSON machinery, **not miniserde itself**: Midiserde re-exports those traits, and the public client and SOAP driver use them too. Do not commit to deleting the remaining VIM adapters until compatibility tests pass with `xml` and `vcsim_compat`. For other generators, make field composition, tag placement and unknown-type behavior independent choices; NSX is a useful design test, not a measured capacity claim. ([Midiserde exports](../../midiserde/src/lib.rs#L41), [VIM client](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/core/client.rs#L275), [SOAP visitor entry](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/xml/de.rs#L361))

**Reading guide.** [Current boundary](#the-same-json-has-three-different-meanings) · [Host API and dependencies](#one-host-api-serves-build-scripts-and-offline-generators) · [Generated Rust and dispatch](#one-builder-owns-the-fields-and-finishes-once) · [Wire gaps and policies](#wire-policies-must-be-explicit-at-each-use-site) · [Migration and scale gates](#migrate-by-codec-and-measure-before-specializing).

**Evidence.** `M/` denotes the [midiserde checkout](../../) at `fdbb424a06455bf92e86e45427d2fd29c4764b98`; `V/` denotes [vim-rs](https://github.com/noclue/vim_rs/tree/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac) at `1a6bd82012a0146f1b510e5e1fa20439e48fc8ac`. Midiserde citations remain repository-relative. Vim-rs citations are pinned to that commit. **Existing** means source or checked-in fixture; **prediction** means a consequence inferred from that source, not a reproduced result. **Proposed** APIs, snippets and thresholds below are design sketches, not compiled code. **Policy** means a choice the binding owner must make. No regeneration, benchmark, live traffic validation or full feature test is claimed.

**Local appendices.** [VI schema and emitter walks](../research_notes/Midiserde%20for%20generated%20JSON%20bindings/vim_build.md) · [VIM client and compatibility inventory](../research_notes/Midiserde%20for%20generated%20JSON%20bindings/vim_runtime.md) · [Derive internals and host design](../research_notes/Midiserde%20for%20generated%20JSON%20bindings/derive_codegen.md) · [Visitor, ownership and replay analysis](../research_notes/Midiserde%20for%20generated%20JSON%20bindings/midi_runtime.md) · [Source census and benchmark design](../research_notes/Midiserde%20for%20generated%20JSON%20bindings/scale.md).

## The same JSON has three different meanings

Consider the literal input `{"key":1,"_typeName":"VirtualDisk","capacityInKB":2}`. **Prediction:** decoding as `VimAny` fails at `key` because no type was selected. Decoding as `Box<dyn VirtualDeviceTrait>` commits to `VirtualDevice` on that first key, ignores the late tag and silently discards `capacityInKB`. Decoding as concrete `VirtualDisk` ignores the tag, finds both required fields and succeeds. A test that checks only `is_ok()` misses the costliest failure. Run this exact string through all three paths, then move the tag first and repeat; assert the concrete identity and capacity, not just the base key. ([V/vim_rs/src/types/mini_de_static.rs:410–459 `PolyCore`](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/types/mini_de_static.rs#L410), [traits.rs:36197–36230](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/types/traits.rs#L36197), [structs.rs:379448–379461](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/types/structs.rs#L379448), [structs.rs:384477–384587](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/types/structs.rs#L384477))

This is why the reusable unit is **an object body that can be driven after someone else consumed its tag**. A derive on a concrete struct knows its fields; it does not know which other structs are legal here, whether a missing tag has a default, or how to wrap the result. Conversely, the dispatcher should not know that `capacityInKB` is required or how many embedded parents `VirtualDisk` has.

### The VI frontend already makes most model decisions

**Existing.** `vim_build` reads the 9.1.0.0 OpenAPI document via Serde/`serde_json`. It classifies schemas, maps discriminator aliases, connects children, prunes `MethodFault` and `Event` descendants, marks recursion, resolves operations and orders the tree. A schema-level single-reference `allOf` can mean parent; the same pattern on a property can mean field type. A direct `Any` child whose sole property is `_value` is a wire envelope, not necessarily a Rust `Box`. The resolver separately chooses borrowed request types, stored values, trait boxes, cycle boxes and outer `Option`. This is input to codegen, not work for a JSON runtime. ([V/vim_build/src/main.rs:21–29](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_build/src/main.rs#L21), [generator.rs:34–78,118–139](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_build/src/generator.rs#L34), [vim_model/loader.rs:47–79,143–257,276–345](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_build/src/vim_model/loader.rs#L47), [rs_emitter/names.rs:70–107,114–205](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_build/src/rs_emitter/names.rs#L70))

The emitted per-type code does the heavy lifting. `structs.rs` flattens fields at generation time, emits map iterators, allocates typed slots and reconstructs parents. `deser.rs` prints the tag-to-factory PHF; handwritten `mini_de_static.rs` drives it. The separate schema-name `StructType` map and preorder intervals answer identity and ancestry questions; `vim_macros`’s inventory field tables answer property-path questions. None is the per-object field lookup. `dyn_serialize.rs` contains comments because `VimObjectTrait: Serialize` already dispatches through the concrete vtable. ([V/vim_build/src/rs_emitter/structs.rs:271–370,574–699,924–1010](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_build/src/rs_emitter/structs.rs#L271), [deser.rs:205–299](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_build/src/rs_emitter/deser.rs#L205), [struct_enum.rs:70–136](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_build/src/rs_emitter/struct_enum.rs#L70), [field_data.rs:138–193](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_build/src/rs_emitter/field_data.rs#L138), [V/vim_rs/src/types/vim_object_trait.rs:10–13](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/types/vim_object_trait.rs#L10), [dyn_serialize.rs:1–2](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/types/dyn_serialize.rs#L1))

Follow one request: `ObjectRetriever` calls `retrieve_properties_ex`; the borrowed request writes `_typeName`, `specSet`, `options`. `VimClient` accepts a borrowed `dyn Serialize + Send + Sync`, the JSON client builds a string and the response comes back as bytes. `RetrieveResult.objects → ObjectContent.prop_set → DynamicProperty.val` ends in `VimAny`; property macros then match variants or downcast. Changing those Rust representations affects consumers even if the JSON is identical. ([V/vim_rs/src/core/pc_retrieve.rs:170–198](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/core/pc_retrieve.rs#L170), [mo/property_collector.rs:567–594](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/mo/property_collector.rs#L567), [core/client.rs:171–226](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/core/client.rs#L171), [core/client.rs:1070–1108](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/core/client.rs#L1070), [types/structs.rs:483643–483649](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/types/structs.rs#L483643), [V/vim_macros/src/lib.rs:705–764,795–819,882–905](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_macros/src/lib.rs#L705))

### Midiserde already supplies the traversal model

**Existing.** Both local locks resolve miniserde 0.1.46; both manifests allow `0.1`, so trait identity depends on resolving the same package instance. `midiserde` 0.1.3 adds derives, flatten builders, adapters, `Value` conversion and output drivers. It re-exports `Serialize`, `Deserialize` and `json`, not the complete `de`, `ser`, `make_place!`, `Error` and `Result` surface. Its derive macros come from `midi-internal`, not upstream `mini-internal`. Current expansions name **both** crates. Changing a `json::from_str` import does not change the parser. ([M/Cargo.lock:855–858](../../Cargo.lock#L855), [V/vim_rs/Cargo.lock:1194–1198](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/Cargo.lock#L1194), [M/midiserde/Cargo.toml:15–57](../../midiserde/Cargo.toml#L15), [M/midiserde/src/lib.rs:41–116](../../midiserde/src/lib.rs#L41), [M/derive/src/de.rs:418–447](../../derive/src/de.rs#L418))

Named generic structs already support rename, defaults, adapters, skips, predicates and flatten; unit string enums can be renamed. The derive rejects payload variants, tuple/newtype structs and generic enums. It emits private helpers in anonymous scopes. A flattened child exposes `accepts_key`, `key`, `finish`, then `build`, but not a stable named VIM factory. Direct keys win, then accepting children in order, then the recognized map; a child catch-all can shadow a sibling. Recognition of `HashMap`/`BTreeMap` is syntactic. The legacy `flatten = "a,b"` list is parsed, not a routing specification. ([M/derive/src/attr.rs:15–28,118–161](../../derive/src/attr.rs#L15), [de.rs:120–196,255–286,455–510](../../derive/src/de.rs#L120), [ser.rs:86–179,395–438](../../derive/src/ser.rs#L86), [M/midiserde/src/lib.rs:84–116,150–234](../../midiserde/src/lib.rs#L84))

**Non-goals.** No OpenAPI parser, VMware types, SOAP/XML reader, simulator error recovery, HTTP client, general untagged-union inference, arbitrary multiple inheritance, new `Deserialize<'de>`, independent JSON engine or promise of `no_std` in Midiserde. No requirement to generate model declarations, docs, domain traits, constructors for business defaults or service methods. No automatic wire changes disguised as refactoring. The output is Rust **items for local types**, not a new object model.

## One host API serves build scripts and offline generators

### Gap 1 — a proc macro is not a callable emitter

**Existing failure.** A generator holding a resolved VI field cannot call the private `ser::derive` or `de::derive` as a normal library, nor request `KeyValueFields::new()`. Printing `#[derive]` would push every expansion into the target build and still hide that builder. The existing emitters already return `proc_macro2` tokens; the compiler-facing boundary is small. Copy `phf_codegen`’s mutable builder, configurable paths and printable result, not its verbatim value strings, panic-on-duplicates or hashing algorithm. ([M/derive/Cargo.toml:11–17](../../derive/Cargo.toml#L11), [M/derive/src/lib.rs:1–22](../../derive/src/lib.rs#L1), [ser.rs:194–217](../../derive/src/ser.rs#L194), [de.rs:290–314](../../derive/src/de.rs#L290), [V/vim_build/src/rs_emitter/deser.rs:277–285](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_build/src/rs_emitter/deser.rs#L277), [phf_codegen 0.14 `Map`](https://docs.rs/phf_codegen/0.14.0/phf_codegen/struct.Map.html))

**Proposed package graph.** Add two ordinary workspace libraries alongside `derive/` and `midiserde/`. `codegen-core/` publishes **`midi-codegen-core`**, an internal host library using the derive crate’s existing `syn`, `quote` and `proc-macro2` dependencies. It owns normalized plans, validation, bounds and emission, and depends on neither runtime nor frontend. `derive/` stays the proc-macro **`midi-internal`**: parse attributes and spans, lower, preserve warnings, lint controls, dummy impls and `compile_error!`. `codegen/` publishes **`midiserde_codegen`**, the ordinary public builder facade; it lowers owned descriptions into the same core. Both frontends exact-pin core. Keep the existing exact runtime-to-macro pin; publish core, frontends, then runtime in a coordinated release. A new host crate boundary costs something for default macro users; benchmark it. ([M/Cargo.toml:1–3](../../Cargo.toml#L1), [M/derive/src/bound.rs:10–85](../../derive/src/bound.rs#L10), [fallback.rs:1–43](../../derive/src/fallback.rs#L1), [attr.rs:239–384](../../derive/src/attr.rs#L239), [M/midiserde/Cargo.toml:35–46](../../midiserde/Cargo.toml#L35))

**Baseline target contract.** The pilot emits public `::miniserde` paths for the protocol. `Runtime::mini()` requires only miniserde and supports ordinary objects, named builders, string enums, explicit slots and consumer hooks. `Runtime::midi()` keeps that same dependency and additionally permits `::midiserde` helpers. Use it for `Family`, Midiserde flatten or built-in adapters. Configure both paths for renamed dependencies, e.g. `Runtime::midi().mini_path("::mini").midi_path("::midi")`. Reject a `Family` under `mini()`; do not silently inline a second dispatcher. The VIM pilot can use `mini()` with its existing registry; the portable family example below uses `midi()`. Both are output profiles of the same emitter, not alternate trait implementations. A [later facade](#optional-end-state-one-direct-runtime-dependency) could change the protocol path without changing the traits.

**Proposed features.** Core’s additive `generator` compiles advanced lowering for the facade; it must not switch derive semantics when host features unify. Optional facade `tokens` exposes `ToTokens`; the builder API itself exposes no `syn` types. Add target `midiserde/bindings` for `Build`, `Dispatch` and typed payload support, off by default, no PHF, transport or macro dependency. Defer `ordered-replay` (implies `bindings`) until bounded capture passes its gates. Keep `full` unchanged during the pilot. Existing `base64`, `time`, `jiff` and deprecated `chrono` are independent target choices; `blocking` and `stream` are unnecessary. Disabling defaults removes Midi macros, not `std` or upstream’s own proc macro. No runtime `codegen` feature and no target dependency on the facade. ([M/midiserde/Cargo.toml:43–57](../../midiserde/Cargo.toml#L43), [M/midiserde/src/lib.rs:52–78,122–145](../../midiserde/src/lib.rs#L52), [miniserde 0.1.46 manifest](https://docs.rs/crate/miniserde/0.1.46/source/Cargo.toml), [Cargo resolver 2](https://doc.rust-lang.org/cargo/reference/resolver.html#feature-resolver-version-2))

For the following **proposed** standalone consumer, paths are illustrative sibling directories after the additions. Use `[build-dependencies]` only for `build.rs`. An offline CLI such as `vim_build` takes `midiserde_codegen` under its own normal `[dependencies]`; the crate compiling its checked-in output takes only the target dependencies. VIM keeps host `phf_codegen` and target `phf` for its existing registry. A host feature cannot enable an adapter in the consumer.

```toml
[build-dependencies]
midiserde_codegen = { path = "../midiserde/codegen" }

[dependencies]
miniserde = "0.1"
midiserde = { path = "../midiserde/midiserde", default-features = false, features = ["bindings"] }
```

### A generator supplies model facts, not source templates

**Proposed surface.** `Object`, `StringEnum` and `Family` collect entries with `&mut self -> &mut Self`; leaf descriptors use consuming setters. Each `build(&self) -> Result<Generated, Diagnostics>` returns owned items implementing `Display` and `write_to(&mut impl io::Write) -> io::Result<()>`. No implicit files, rustfmt runs or Cargo directives. Hold one type’s output at a time; retain compact name/shape summaries for graph checks. `Direction::{Serialize, Deserialize, Both}` controls bounds and hooks. Default generated object policy: reject duplicate recognized fields, ignore unknown fields, never infer optionality or omit `None` implicitly. Family defaults are stricter than VIM’s; they are described below.

Here the application owns `Base { id: u64 }`, `Card { base: Base, label: Option<String> }` and `enum Node { Card(Card), Text(String) }`. `Base` is embedded, not a nested wire object. `object(tag, variant, builder)` selects a detached body; `payload(tag, variant, wire_type)` creates an envelope. A family object variant delegates output to the concrete serializer, which already supplies the tag. A payload variant owns both wrapper keys. The module containing the types includes `include!(concat!(env!("OUT_DIR"), "/codecs.rs"));` once.

```rust
// Proposed build.rs; the model is fixed here, so there is no external schema input.
use midiserde_codegen::{Builder, Direction, Family, Field, Object, Order, Runtime, Tag, TagRead};
use std::{env, fs::File, io::{BufWriter, Write}, path::PathBuf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=build.rs"); // also print each schema/config path if used
    let card = Object::new("Card")
        .runtime(Runtime::midi()).direction(Direction::Both)
        .tag(Tag::literal("kind", "card").read(TagRead::Ignore))
        .parent("base", "Base")
        .field(Field::required("id", "u64").at(["base", "id"]).rename("cardId"))
        .field(Field::optional("label", "String").omit_none())
        .named_builder(Builder::public("CardFields"))
        .build()?;
    let node = Family::new("Node")
        .runtime(Runtime::midi()).direction(Direction::Both)
        .tag("kind").order(Order::First).payload_key("data")
        .object("card", "Card", "CardFields")
        .payload("text", "Text", "String")
        .build()?;
    let path = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("codecs.rs");
    let mut out = BufWriter::new(File::create(path)?);
    writeln!(out, "{card}")?;
    node.write_to(&mut out)?;
    out.flush()?;
    Ok(())
}
```

**Offline** uses exactly the same descriptors. This slice is intentionally restricted to the real `KeyValue`, two required strings with no stored parent. `tdf.field_type` includes outer optionality in general; passing that blindly to `Field::optional` would double-wrap the slot. The surrounding emitter owns file headers, declarations and VIM bridges. Extend its error type with a conversion from `Diagnostics`. ([V/vim_rs/src/types/structs.rs:84974–85090](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/types/structs.rs#L84974), [V/vim_build/src/printer.rs:15–24](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_build/src/printer.rs#L15), [rs_emitter/names.rs:70–80](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_build/src/rs_emitter/names.rs#L70))

```rust
// Proposed vim_build emitter body; s, tdf and printer are existing frontend inputs.
let name = to_type_name(&s.name);
let mut codec = Object::new(&name);
codec.runtime(Runtime::mini()).direction(Direction::Both)
    .tag(Tag::literal("_typeName", s.discriminator()).read(TagRead::Ignore))
    .duplicates(Duplicates::Replace).unknown_fields(UnknownFields::Ignore)
    .named_builder(Builder::public(format!("{name}Fields")));
for f in s.fields.values() {
    codec.field(Field::required(to_field_name(&f.name), tdf.field_type(f)?)
        .rename(&f.name));
}
let items = codec.build()?;
for line in items.to_string().lines() { printer.println(line)?; }
// Then print the VI-only FieldsBuilder impl in the same module.
```

**Implementation contract.** Lower into an ordered `ItemPlan` with target identifier, generics and `where` predicates, paths, direction and origins. Split `WriteStep` (wire key, access path, predicate, adapter) from `ReadRoute` (accepted keys, slot ID, initializer, visitor, missing/null/duplicate rule) and a `Construct` tree of parent literals and typed `Take(slot)` leaves. A family plan references stable model IDs, canonical tags, aliases, allowed members, shape and conversion functions. Store paths as parsed syntax, wire names as escaped literals. Validate the graph before printing: ambiguous aliases, two writers of one key, conflicting inherited/tag names, competing catch-alls, missing or multiply taken slots, unsupported profiles, public helper collisions, inconsistent family tag/serializer and contradictory skips must identify both origins. For separately built items the frontend supplies the cross-item check using the same summaries; do not imply `build()` can reflect on unrelated Rust types.

`Diagnostics: Display + Error` aggregates direction, code, schema path, Rust type, field and related origin. Keep I/O errors separate. Reject trailing tokens, macros and arbitrary code in restricted path/type arguments; rustc still checks visibility, lifetimes, signatures and trait bounds. Emit absolute paths, fresh helper names/lifetimes and indexed locals; isolate helper scopes. Preserve raw identifiers separately from wire spelling. Derive-only compatibility keeps its current bounds, hidden `Deserialize::default()` dependency and warnings; **new generated code must not name hidden APIs**. Version output headers with the generator, tested target range and required features. Parse and compile rendered source, test renamed dependencies and normalized regeneration; `Display` is not a source formatter. Prefer extraction over maintaining two string emitters; use synthesized derives only as a parity oracle. ([M/derive/src/de.rs:103–139,364–403](../../derive/src/de.rs#L103), [M/derive/src/ser.rs:247–299](../../derive/src/ser.rs#L247), [upstream hidden default](https://docs.rs/miniserde/0.1.46/src/miniserde/de/mod.rs.html#219-228), [M/midiserde/tests/compiletest.rs:11–70](../../midiserde/tests/compiletest.rs#L11))

## One builder owns the fields and finishes once

### Gap 2 — inheritance needs a tag-free field body

`VirtualVmxnet3Vrdma` writes `virtual_vmxnet_3_.virtual_vmxnet_.virtual_ethernet_card_.virtual_device_.key` simply as `"key"`. A marker-only prefix disappears, but an empty intermediate above stored data remains. Flattening every public parent serializer would also repeat its `_typeName`. **Start with a single base-first plan per leaf**, one tag, one field match and bottom-up construction. For small schemas, flattening separate *untagged* body structs works; it costs boxed maps and repeated routing. Route extras only after the whole hierarchy. Test the Vrdma chain with key, `macAddress`, `uptv2Enabled` and `deviceProtocol`, an empty intermediate, an inherited/local collision and exactly one tag. ([V/vim_rs/src/types/structs.rs:387322–387455](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/types/structs.rs#L387322), [structs.rs:387578–387667](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/types/structs.rs#L387578), [V/vim_build/src/vim_model/types.rs:583–639](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_build/src/vim_model/types.rs#L583), [M/derive/src/ser.rs:97–139](../../derive/src/ser.rs#L97))

**Representative generated Rust** for `Card` follows. Imports are shortened for reading. `next` lends its value until traversal resumes; the tag literal has static storage. Emit a loop, not recursive `next()` for long omitted runs. Store computed strings or borrowing adapter wrappers **in the iterator**; never return a reference to a temporary. A request such as `RetrievePropertiesExRequestType<'a>` needs a distinct iterator borrow `'b`, `Direction::Serialize` and no read or `'static` bound. ([M/derive/src/ser.rs:28–77,291–334](../../derive/src/ser.rs#L28), [V/vim_build/src/rs_emitter/mo.rs:316–472](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_build/src/rs_emitter/mo.rs#L316), [V/vim_rs/src/mo/property_collector.rs:567–594](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/mo/property_collector.rs#L567))

```rust
use miniserde::{de, ser, Deserialize, Error, Result, Serialize};
use std::borrow::Cow;

struct CardMap<'a> { data: &'a Card, step: usize }
impl Serialize for Card {
    fn begin(&self) -> ser::Fragment<'_> {
        ser::Fragment::Map(Box::new(CardMap { data: self, step: 0 }))
    }
}
impl ser::Map for CardMap<'_> {
    fn next(&mut self) -> Option<(Cow<'_, str>, &dyn Serialize)> {
        loop {
            let i = self.step;
            self.step += 1;
            match i {
                0 => return Some((Cow::Borrowed("kind"), &"card")),
                1 => return Some((Cow::Borrowed("cardId"), &self.data.base.id)),
                2 => if let Some(v) = &self.data.label {
                    return Some((Cow::Borrowed("label"), v));
                },
                _ => return None,
            }
        }
    }
}
```

### Gap 3 — expose one typed construction path to two callers

The VIM `Map::finish` already consumes required slots through `build`, even on an unattached builder. The registry instead calls `FieldsBuilder::build_boxed` **without** first calling `finish`. Midiserde `FlattenMap<T>` requires **both** `finish` and `build` in sequence. They cannot be substituted by name. Preserve VIM’s named shape for compatibility, with `new()` detached and `with_output` attached. A single terminal method drains any pending extra, finishes actual flatten children once, checks required fields, narrows slots and constructs the value. A generated guard also prevents repeat completion for all-optional bodies. ([V/vim_build/src/rs_emitter/structs.rs:1100–1130](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_build/src/rs_emitter/structs.rs#L1100), [V/vim_rs/src/types/mini_de_static.rs:251–302](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/types/mini_de_static.rs#L251), [M/midiserde/src/lib.rs:84–107](../../midiserde/src/lib.rs#L84))

```rust
miniserde::make_place!(CardPlace);
impl Deserialize for Card {
    fn begin(out: &mut Option<Self>) -> &mut dyn de::Visitor { CardPlace::new(out) }
}
impl de::Visitor for CardPlace<Card> {
    fn map(&mut self) -> Result<Box<dyn de::Map + '_>> {
        Ok(Box::new(CardFields::with_output(&mut self.out)))
    }
}
pub struct CardFields<'a> {
    f0: Option<u64>, f1: Option<String>, seen: u8, done: bool,
    out: Option<&'a mut Option<Card>>,
}
impl CardFields<'static> {
    pub fn new() -> Self {
        Self { f0: None, f1: None, seen: 0, done: false, out: None }
    }
}
impl<'a> CardFields<'a> {
    fn with_output(out: &'a mut Option<Card>) -> Self {
        Self { out: Some(out), f0: None, f1: None, seen: 0, done: false }
    }
    fn build(&mut self) -> Result<Card> {
        if std::mem::replace(&mut self.done, true) { return Err(Error); }
        let base = Base { id: self.f0.take().ok_or(Error)? };
        Ok(Card { base, label: self.f1.take() })
    }
}
impl de::Map for CardFields<'_> {
    fn key(&mut self, k: &str) -> Result<&mut dyn de::Visitor> {
        if self.done { return Err(Error); }
        let bit = match k {
            "cardId" => 1, "label" => 2,
            _ => return Ok(<dyn de::Visitor>::ignore()), // includes ignored direct tag
        };
        if self.seen & bit != 0 { return Err(Error); }
        self.seen |= bit;
        match bit {
            1 => Ok(<u64 as Deserialize>::begin(&mut self.f0)),
            _ => Ok(<String as Deserialize>::begin(&mut self.f1)),
        }
    }
    fn finish(&mut self) -> Result<()> {
        let card = self.build()?;
        if let Some(out) = self.out.take() { *out = Some(card); }
        Ok(())
    }
}
```

For the offline example `vim_build` still emits the following adapter. Private `build` is accessible in the same module; if a family lives elsewhere expose only a deliberate crate-visible constructor/terminal function. Preserve public paths, visibility, trait impls and pruned `new(Some(id))` signatures or schedule a breaking release. For an existing Midiserde flatten child the adapter’s terminal body is instead `inner.finish()?; wrap(inner.build()?)`. Test attached and detached success, missing fields, empty objects, the final extra, a second completion and failure before assignment. ([V/vim_rs/src/types/mod.rs:1–25](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/types/mod.rs#L1), [structs.rs:85033–85090](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/types/structs.rs#L85033))

```rust
impl FieldsBuilder for KeyValueFields<'static> {
    fn build_boxed(&mut self) -> miniserde::Result<Box<dyn super::vim_object_trait::VimObjectTrait>> {
        Ok(Box::new(self.build()?))
    }
}
```

### Gap 4 — dispatch must erase the builder, not its destination

**Proposed target module.** `Deserialize: Sized`; there is no `dyn Deserialize`. The parser loans one child visitor at a time. A factory cannot safely manufacture a `T::begin(&mut tmp).map()?` and store that map alongside its own `tmp`. It would retain a borrow into its owner; `Pin` alone does not establish exclusivity or drop order. Use upstream’s documented `make_place!` and let the outer map alone borrow the output. The detached decoder owns its slots. Below is the **strict first-tag path** of `midiserde::bindings`, omitting its trivial constructor (`tag = selected = None`) and optional policies. ([miniserde `de`:202–286](https://docs.rs/miniserde/0.1.46/src/miniserde/de/mod.rs.html#202-286), [place.rs:25–38](https://docs.rs/miniserde/0.1.46/src/miniserde/place.rs.html#25-38), [Box internals:212–290](https://docs.rs/miniserde/0.1.46/src/miniserde/de/impls.rs.html#212-290))

```rust
pub trait Build<O> {
    fn field<'s>(&'s mut self, k: &str) -> Result<&'s mut dyn de::Visitor>;
    fn complete(self: Box<Self>) -> Result<O>;
}
pub type Factory<O> = fn() -> Box<dyn Build<O>>;
pub struct Dispatch<'a, O> {
    out: &'a mut Option<O>, tag_key: &'static str,
    lookup: fn(&str) -> Option<Factory<O>>,
    tag: Option<String>, selected: Option<Box<dyn Build<O>>>,
}
impl<O: 'static> Dispatch<'_, O> {
    fn resolve(&mut self) -> Result<()> {
        if let Some(tag) = self.tag.take() {
            let factory = (self.lookup)(&tag).ok_or(Error)?;
            self.selected = Some(factory());
        }
        Ok(())
    }
}
impl<O: 'static> de::Map for Dispatch<'_, O> {
    fn key(&mut self, k: &str) -> Result<&mut dyn de::Visitor> {
        self.resolve()?; // previous tag visitor has returned
        if k == self.tag_key {
            if self.selected.is_some() { return Err(Error); }
            return Ok(<String as Deserialize>::begin(&mut self.tag));
        }
        self.selected.as_mut().ok_or(Error)?.field(k)
    }
    fn finish(&mut self) -> Result<()> {
        self.resolve()?; // tag-only object
        let value = self.selected.take().ok_or(Error)?.complete()?;
        *self.out = Some(value);
        Ok(())
    }
}
```

**Representative generated family glue.** `NodeCard` is private to this registration; a different family may wrap the same body differently. `Payload<T,O>` owns an initially empty `Option<T>`, checks its configured key and a seen bit, lends `T::begin` and wraps the taken value on `complete`. The callback is selected by tag, not inferred from `T`.

```rust
use midiserde::bindings::{Build, Dispatch, Factory, Payload};
miniserde::make_place!(NodePlace);
impl Deserialize for Node {
    fn begin(out: &mut Option<Self>) -> &mut dyn de::Visitor { NodePlace::new(out) }
}
impl de::Visitor for NodePlace<Node> {
    fn map(&mut self) -> Result<Box<dyn de::Map + '_>> {
        Ok(Box::new(Dispatch::new(&mut self.out, "kind", lookup_node)))
    }
}
struct NodeCard(CardFields<'static>);
impl Build<Node> for NodeCard {
    fn field(&mut self, k: &str) -> Result<&mut dyn de::Visitor> {
        de::Map::key(&mut self.0, k)
    }
    fn complete(mut self: Box<Self>) -> Result<Node> {
        self.0.build().map(Node::Card) // no Map::finish here
    }
}
fn lookup_node(tag: &str) -> Option<Factory<Node>> {
    match tag {
        "card" => Some(|| Box::new(NodeCard(CardFields::new()))),
        "text" => Some(|| Box::new(Payload::<String, Node>::new("data", |s| Ok(Node::Text(s))))),
        _ => None,
    }
}

impl Serialize for Node {
    fn begin(&self) -> ser::Fragment<'_> {
        match self {
            Node::Card(card) => Serialize::begin(card),
            Node::Text(s) => ser::Fragment::Map(Box::new(TextMap(s, 0))),
        }
    }
}
struct TextMap<'a>(&'a String, u8);
impl ser::Map for TextMap<'_> {
    fn next(&mut self) -> Option<(Cow<'_, str>, &dyn Serialize)> {
        match self.1 {
            0 => { self.1 = 1; Some((Cow::Borrowed("kind"), &"text")) }
            1 => { self.1 = 2; Some((Cow::Borrowed("data"), self.0)) }
            _ => None,
        }
    }
}
```

The round-trip oracles are `Node::Card(Card { base: Base { id: 7 }, label: None })` ↔ `{"kind":"card","cardId":7}` and `Node::Text("hi".into())` ↔ `{"kind":"text","data":"hi"}`. An object arm does not generate a second wrapper. An envelope arm does not flatten its payload.

**Ownership invariant.** `'static` applies to owned erased state, never the destination or incoming `&str`. Resolve at the next `key` or `finish`, then lend exactly one slot; do not save that child visitor. Empty, wrong-kind, unknown and repeated tags fail in strict mode. On error abandon the map and drop partial state without a `Drop` commit. A driver may call `key` before checking the colon, skip `finish` on failure or reject trailing bytes after a local finish. Only the successful top-level return publishes a document. Test malformed colon, nested failure, tag-only, wrong family, failed cast, trailing junk, unwind and drop order. A dedicated string visitor could later resolve a static entry without allocating an owned tag. ([miniserde JSON driver:30–183](https://docs.rs/miniserde/0.1.46/src/miniserde/json/de.rs.html#30-183), [V/vim_rs/src/types/mini_de_static.rs:399–459](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/types/mini_de_static.rs#L399))

**Coherence.** Generate impls in the crate owning the model or a local newtype. `Box<dyn LocalTrait>` works in VIM because `Box` is fundamental, the principal trait is local and miniserde’s generic `Box<T>` decoder requires sized `T: Deserialize`. This is not permission to implement an external trait for arbitrary `Vec<Foreign>`, a foreign trait object or every `Box<T>`. Do not add a second `Serialize` for a trait object already implementing it via a supertrait. Emit a local place/holder, closed enum or checked narrowing adapter instead. A preorder interval can reject a wrong family but cannot cast a vtable: use the generated `CastFrom` match and checked `Any` downcast before writing output. Compile downstream mock and orphan-rule fixtures, including repeated use of the same payload type. ([V/vim_build/src/rs_emitter/trait_emitter.rs:165–250,358–405](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_build/src/rs_emitter/trait_emitter.rs#L165), [V/vim_rs/src/types/convert.rs:5–33](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/types/convert.rs#L5), [Rust coherence rules](https://doc.rust-lang.org/reference/items/implementations.html#trait-implementation-coherence))

## Wire policies must be explicit at each use site

### Gap 5 — presence, null, defaults and duplicate keys are independent

`{"version":"1"}` leaves `UpdateSet.filter_set` absent, `{"version":"1","filterSet":[]}` builds `Some(empty)`, and explicit `null` is predicted to fail: the field slot is `Option<Vec<_>>` but its visitor is for `Vec<_>`. The null test is commented out. Midiserde’s ordinary `Option<T>` field instead occupies `Option<Option<T>>` initialized to `Some(None)` by upstream’s hidden default, so null is accepted and a custom missing fallback can already be bypassed. `with` starts empty; skipped reads use `Default`. VIM’s `defaults` feature generates Rust construction conveniences, not recovery from invalid input. ([V/vim_rs/src/types/structs.rs:486462–486509](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/types/structs.rs#L486462), [tests/serde_test.rs:5–37](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/tests/serde_test.rs#L5), [M/derive/src/de.rs:100–139,178–188](../../derive/src/de.rs#L100), [miniserde `Option`:295–315](https://docs.rs/miniserde/0.1.46/src/miniserde/de/impls.rs.html#295-315), [V/vim_build/src/rs_emitter/defaults.rs:79–196](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_build/src/rs_emitter/defaults.rs#L79))

**Proposed field rules.** `required(name,T)` and `optional(name,T)` both begin with empty `Option<T>` and drive `T`; the first takes `ok_or(Error)?`, the second takes the slot unchanged. For a normally non-null `T`, `.nullable()` drives `Option<T>` into a fresh outer slot: `None` missing, `Some(None)` null, `Some(Some(v))` present. Required-nullable still rejects missing. Optional-nullable must explicitly collapse or preserve the three states in a suitable model. Use a rejecting adapter when `T` itself accepts null but the schema forbids it. Apply `.default_with(path)` on absence only; `.omit_none()` and output predicates are independent. Aliases share one seen bit. `Duplicates::Replace` decodes **each** occurrence and keeps the last successful value; an invalid earlier occurrence is still fatal. Keep a separate seen bit for seeded slots. Test all four presence combinations, defaults, missing required, aliases repeated under different spellings and bad-then-good values.

### Gap 6 — tags need an entry-point contract

**Compatibility policy.** Preserve the literal VIM split initially. Ordinary concrete objects ignore even contradictory `_typeName`. `VimAny` and an unseeded holder require the first key to be `_typeName`; holders reject value results. A typed box or seeded single field such as `deviceInfo: Description` chooses its schema default at the first non-tag key or at close for `{}`. Explicit unknown first tags still fail. After selection the existing adapters ignore further tags, even malformed repeats. `VirtualHardware.device` drives ordinary trait boxes per element; `ArrayOfVirtualDevice` drives initially unseeded `VimObjectHolder`s and casts each. Test identical untagged items in both arrays, wrong-family elements, empty arrays, duplicate tags and nested independent selections. ([V/vim_rs/src/types/mini_de_static.rs:230–245,284–336,410–479](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/types/mini_de_static.rs#L230), [structs.rs:384417–384424](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/types/structs.rs#L384417), [structs.rs:371212–371220](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/types/structs.rs#L371212), [deserialize.rs:20346](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/types/deserialize.rs#L20346))

**Portable policy.** Make the tag key, aliases, allowed family, missing-tag action, order and duplicate behavior explicit. `Order::First` requires one leading string tag unless an explicit default is configured; with a default, reject later tags rather than silently degrading. `TagRead::{Ignore, Check, Capture}` controls direct concrete reading separately. Resolve by stable ID or canonical wire name, never case-converted Rust spelling: the generated default `"VirtualScsiController"` differs from the wire `"VirtualSCSIController"`, predicting an untagged lookup miss. Characterize that case and `SolutionsVMSource` before approving a fix. Reject conflicting aliases and wrong-family tags; a catch-all must not manufacture a claimed trait subtype. ([V/vim_build/src/rs_emitter/trait_emitter.rs:165–197](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_build/src/rs_emitter/trait_emitter.rs#L165), [V/vim_rs/src/types/traits.rs:36862](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/types/traits.rs#L36862), [deserialize.rs:20745](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/types/deserialize.rs#L20745), [traits.rs:15445](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/types/traits.rs#L15445), [deserialize.rs:17469](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/types/deserialize.rs#L17469))

### Gap 7 — open enums and value envelopes are different sums

`Other_(String)` round-trips a future enum literal; a closed `StructType` must reject it. Midiserde’s unit-enum derive does neither payload preservation nor tagged variants. Add `StringEnum::new("Mode").variant("On","on").unknown(Unknown::StringVariant("Other_"))` or `Unknown::Reject`; allow delegation to existing `as_str`/`from_str` via named adapter paths to avoid duplicating VIM PHFs. Test escaped strings, unknown spelling round-trip, closed rejection and collisions. Do not treat a future enum literal as an unknown object family. ([M/derive/src/de.rs:455–510](../../derive/src/de.rs#L455), [V/vim_build/src/rs_emitter/enum_impls.rs:67–179](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_build/src/rs_emitter/enum_impls.rs#L67), [struct_enum.rs:154–176](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_build/src/rs_emitter/struct_enum.rs#L154))

`{"_typeName":"string","other":"x"}` can supply a `VimAny` payload because its adapter forwards **every non-tag key**. Standalone `ValueElements` ignores `other`, requires `_value`, always buffers it as `Value` and can accept `_value` before `_typeName`. Repeated values can therefore differ even in when a malformed payload fails. Preserve both paths in VIM until explicitly changed. For new families require exactly one configured payload key and reject other wrapper keys by default. Emit a two-step tag/payload writer and one typed payload visitor per wire conversion, with separate wrap functions for `string`, `dateTime` and `anyURI` even though each holds `String`. Compare both orders, absent, wrong-key, duplicate and malformed payloads and inspect actual variant and nested fields. A custom `Seq` can narrow at the next `element` or `finish` to avoid a second holder vector; a `Vec` result still retains all elements. ([V/vim_rs/src/types/mini_de_static.rs:210–245,316–336](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/types/mini_de_static.rs#L316), [deserialize.rs:23347–23389](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/types/deserialize.rs#L23347), [boxed_types.rs:18719–18778](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/types/boxed_types.rs#L18719), [V/vim_build/src/rs_emitter/deser.rs:249–275](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_build/src/rs_emitter/deser.rs#L249))

### Gap 8 — codecs follow wire nodes, not Rust types

**Prediction:** `{"_typeName":"base64Binary","_value":"AQI="}` can fail to read its own emitted representation. `PrimitiveBinary` writes a string but both registry paths request plain `Vec<u8>`, whose ordinary visitor expects a sequence. Direct binary fields instead use `Base64`; certificate arrays and method results such as `DownloadDescriptionTree` warrant separate probes. Never reinterpret all byte vectors globally. Preserve current VIM behavior in the parity branch, then decide each correction against schema and captured responses. ([V/vim_rs/src/types/boxed_types.rs:18733–18738,18772](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/types/boxed_types.rs#L18733), [deserialize.rs:16053](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/types/deserialize.rs#L16053), [structs.rs:179687,179741](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/types/structs.rs#L179687), [mo/host_assignable_hardware_manager.rs:28–31](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/mo/host_assignable_hardware_manager.rs#L28), [miniserde vector visitor:411–429](https://docs.rs/miniserde/0.1.46/src/miniserde/de/impls.rs.html#411-429))

**Proposed.** Attach a codec at every wire node: optional inner field, array element, envelope payload and operation root. Simple `.with(path)` means `serialize(&T) -> Fragment<'_>` and `begin(&mut Option<T>) -> &mut dyn Visitor`; use `midiserde::with::base64` on the inner bytes, not the outer option. Generate borrowing element wrappers or a sequence adapter for lists. For transformed storage, `.slot(path)` names a module with `type Slot`, `init() -> Slot`, `begin(&mut Slot) -> &mut dyn Visitor`, `take(&mut Slot) -> Result<FieldType>`; it owns missing handling for that field. A VI module can initialize a holder with schema identity but no object, and perform a checked cast on take. Reuse the same conversion for direct and replay paths. Test empty, invalid, optional, boxed and array base64 plus plain numeric arrays; measure encoded-string allocation and the effect of VIM’s `base64` 0.22 versus Midi’s 0.23. ([M/midiserde/src/with/base64.rs:23–41](../../midiserde/src/with/base64.rs#L23), [M/midiserde/Cargo.toml:21](../../midiserde/Cargo.toml#L21), [V/vim_rs/Cargo.toml:45](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/Cargo.toml#L45), [V/vim_build/src/rs_emitter/structs.rs:850–905](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_build/src/rs_emitter/structs.rs#L850))

### Gap 9 — unknown fields, pruned types and unknown tags need separate storage

`{"_typeName":"VAppPropertyFault","label":"Product Version"}` illustrates deliberate loss: the registered child builds `MethodFault` with `type_ = Some(StructType::VAppPropertyFault)` and extras; missing required **child** fields are not checked. Its dynamic Rust identity remains `MethodFault`. Direct base decoding maps absent, self or unknown tags to `None`, may retain a known unrelated type, and a seeded tag wins. A completely unregistered `VimAny` tag instead fails. Direct `{}` can be a valid `MethodFault`, relevant to HTTP error classification. `Event` uses the same pruning approach. ([V/vim_rs/src/types/deserialize.rs:21483](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/types/deserialize.rs#L21483), [structs.rs:489280–489355,489425–489496](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/types/structs.rs#L489280), [vim_object_trait.rs:27495–27502](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/types/vim_object_trait.rs#L27495), [tests/serde_test.rs:109–188](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/tests/serde_test.rs#L109))

`UnknownFields::{Ignore, Reject, Capture(member)}` should operate after all declared routes. For capture, own the pending key and slot, flush **before every subsequent key and at build**, and apply the duplicate policy. VIM’s `HashMap<String, Value>` overwrites repeated extras, emits unsorted entries and does not filter collisions. For new bindings reserve the tag, known keys and aliases; filter conflicting extras on write and expose a fallible preflight for callers wanting rejection. A dynamic `Tag::via(path)` can borrow a preserved name or fall back to a base. Keep recognized pruning a frontend choice with a checked family ID. Truly unknown tags need rejection or an explicit opaque variant holding the raw decoded name and body; a `Value` body promises semantic data, not original bytes. Test a last-only extra, repeated extra, nested fault argument, injected reserved key, wrong-family known type and unknown subtype through direct and dynamic paths.

### Gap 10 — late tags require an explicit fidelity and memory budget

**Existing trap.** Parsing the opening disk example into `Value` first can move `_typeName` before `key`, changing the selected type. A key `"A"` still sorts before `"_"`. `Value::Object` uses a `BTreeMap`; nested duplicates are lost. Even `Vec<(String, Value)>` saves order and duplicates only at the outer level. Midi’s `from_value`/`to_value` recurse, unlike upstream’s iterative text traversal. Midi routes nonnegative `I64` through `nonnegative`; VIM’s helper sends every `I64` to `negative`. `to_value` retains signed and nonfinite fragments whereas JSON text can normalize the latter to `null`. `TaskTracker::wait<T>` currently goes through JSON text, `Value`, then replay, or decodes literal `null` on absence; it does not unwrap a primitive `_value`. Keep the helper and task paths until tests cover unsigned targets, nonfinite values, missing results and envelopes. ([miniserde object:15–27](https://docs.rs/miniserde/0.1.46/src/miniserde/json/object.rs.html#15-27), [M/midiserde/src/value.rs:48–80,102–107,129–162](../../midiserde/src/value.rs#L48), [V/vim_rs/src/types/mini_helpers.rs:8–50](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/types/mini_helpers.rs#L8), [core/tasks.rs:204–245](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/core/tasks.rs#L204), [miniserde JSON writer:64–70](https://docs.rs/miniserde/0.1.46/src/miniserde/json/ser.rs.html#64-70))

**Decision.** Ship `Order::First` first; do not claim generic order independence. Keep VIM’s existing standalone buffered wrapper as a compatibility adapter. Where the protocol allows arbitrary order, a later `Order::Buffered(limits)` must hold the undecided prefix, potentially the whole object if absence chooses a default at close. Capture only the payload for a wrapper if extras are unconditionally ignored. At each key and at finish drain the pending capture, resolve the tag, replay each saved member through `selected.field(key)` in encounter order, then resume direct forwarding. Finish replayed child containers, **not the selected object** until its real close. Never silently choose a base on overflow.

For a loss-aware implementation record a flat event tape of owned keys, strings, numeric event kinds, scalars and matching container boundaries via ordinary `Visitor`/`Map`/`Seq`. This preserves nested repeats and order, not escapes, whitespace or number lexemes. Check entry, byte, token, depth, total live capture and cumulative replay-work limits **before** retaining data; share work/depth fuel across reentrant replay. A bounded recursive replay is defensible only under an enforced conservative stack limit. Unbounded stack safety needs an audited iterative event driver or an input-indexing pass on the original text, not repeated nested calls to another parser. Do not copy upstream’s lifetime erasure. For document-wide guarantees cap bytes before collection and use a driver/prepass: `T::begin` carries no shared context and `string()` sees already-unescaped data. Test escaped tags, nested late tags, duplicate bad-then-good keys across the boundary, exact-limit and one-over cases, small-stack teardown and work amplification. A DOM shortcut is acceptable only when its losses are agreed. ([Visitor and replay appendix](../research_notes/Midiserde%20for%20generated%20JSON%20bindings/midi_runtime.md), [miniserde driver:39–70,130–176](https://docs.rs/miniserde/0.1.46/src/miniserde/json/de.rs.html#39-70))

### Gap 11 — serialization and error boundaries limit what helpers can promise

`Serialize::begin` and `Map::next` have no validation error channel. Reject static collisions at generation and provide optional model prevalidation for dynamic conflicts, nonfinite numbers or domain constraints. Upstream `Error` is a unit value: generated code cannot recover field paths or input offsets from it. Keep rich generator diagnostics separate from runtime errors. Preserve VIM’s UTF-8, type/operation context, `MethodFault` versus parse failure, and higher-level communication versus internal error mapping. Better runtime paths need a separate context-aware driver or validation API; do not retrofit global mutable error state. Test malformed UTF-8, an invalid known field, fault bodies, Unicode previews and zero-byte optional response versus whitespace, `null` and `[]`. ([miniserde `ser`:100–133](https://docs.rs/miniserde/0.1.46/src/miniserde/ser/mod.rs.html#100-133), [unit error](https://docs.rs/miniserde/0.1.46/src/miniserde/error.rs.html#8), [V/vim_rs/src/core/client.rs:280–363,1234–1261](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/core/client.rs#L280), [core/error.rs:248–269](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/core/error.rs#L248))

**Streaming is output-only here.** The direct decoder walks an already available `&str`; it avoids a second tree, not the input bytes or final typed vectors. `blocking::to_reader(&request)` can serialize a short borrow. `stream::to_body(T)` requires owned `Send + 'static` input; wrapping a short borrow in `Arc` does not extend it. Sized bodies walk twice, so skip predicates, adapters and iteration order must be stable. Chunk limits do not bound base64 strings, retained application data or recursive model drop. Keep VIM’s present string/log path; evaluate owned snapshots separately. Compare exact string, one-byte blocking and owned sized/unsized output, releasing frames and checking cancellation, poisoning and mismatched lengths. ([M/midiserde/src/blocking/mod.rs:1–56,123–138](../../midiserde/src/blocking/mod.rs#L1), [stream/mod.rs:286–317](../../midiserde/src/stream/mod.rs#L286), [json_stream/ser.rs:43–105](../../midiserde/src/json_stream/ser.rs#L43), [V/vim_rs/src/core/client.rs:1070–1123](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/core/client.rs#L1070))

## Migrate by codec and measure before specializing

### Keep XML decisions behind a VIM-owned seam

**Existing coupling.** `xml` adds `DataTypeAware` bounds even when `unmarshal` chooses JSON. SOAP consumes shared request fragments and drives the same visitors; it may deliver `#text`, child names or an empty sequence. `ManagedObjectReference` already accepts `@type` and `#text` in JSON-only builds but writes `type` and `value`. More subtly, compiled-in `xml` changes the shared pruned builder: when it knows a subtype it may route an extra through `ApiTypedValueVisitor`. Probe direct `{"_typeName":"InvalidArgument","invalidProperty":7}` in both orders. **Prediction:** ordinary capture without `xml`, possible rejection for the schema string with `xml` and tag first, generic capture if the extra came first. A build that compiles is not proof of parity. ([V/vim_rs/src/core/client.rs:293–363](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/core/client.rs#L293), [xml/client.rs:648–704](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/xml/client.rs#L648), [xml/de.rs:456–496](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/xml/de.rs#L456), [V/vim_build/src/rs_emitter/structs.rs:1046–1095](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_build/src/rs_emitter/structs.rs#L1046), [V/vim_rs/src/types/structs.rs:489425–489481](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/types/structs.rs#L489425), [api_field_registry.rs:38407–38417](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/types/api_field_registry.rs#L38407), [api_typed_visitor.rs:65–138](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/types/api_typed_visitor.rs#L65))

**Proposed seam.** VIM supplies alias routes, a seeded slot module, registry lookup/narrowing, legacy envelope routing and, when needed, an extras adapter with owned state and `shift`, `begin_unknown(key, resolved_id)` and `take` operations. Only that adapter knows `ApiFieldType`, `#[cfg(feature="xml")]` and typed extra coercion. Keep affected emitters intact until those hooks prove sufficient. `vcsim_compat` implies `xml`; its client-only tolerance swallows selected map completion failures **after** closing an element. Moving a required-field failure earlier into `key`, publishing a partial child or accepting invalid JSON globally would change recovery. Leave XML driver options, sibling `<returnval>` handling, registries, SOAP metadata and tolerant finalization in VIM. Exercise missing `OptionDef.optionType` followed by a valid sibling, strict public XML versus tolerant internal entry and strict JSON under the same build. ([V/vim_rs/Cargo.toml:18–42](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/Cargo.toml#L18), [xml/de.rs:28–101,408–434](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/xml/de.rs#L28), [tests/vcsim_xml_regression.rs:46–111](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/tests/vcsim_xml_regression.rs#L46))

**One implementation per type per direction.** Use separate test crates or private wrappers for side-by-side comparisons. Switch the generator per type/direction, not mutually exclusive Cargo features that unify in downstream graphs. A private JSON wrapper isolates semantics but does not replace direct user calls. Keep public `mini_helpers`, `mini_de_static`, `lookup_type`, `TypeInfo`, `*Fields`, `Value`, `VimAny` and mock `VimClient` signatures through forwarding shims where feasible. ([V/vim_rs/src/types/mod.rs:1–25](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/types/mod.rs#L1), [tests/support/mock_vim_client.rs:229–265](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/tests/support/mock_vim_client.rs#L229), [src/perf/registry.rs:113–119](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/perf/registry.rs#L113))

### Optional end state: one direct runtime dependency

**Proposed, deferred.** If consumers need only one manifest entry, publish `midiserde::protocol` without a feature gate. Inside it, `pub use miniserde::{de, ser, json, Error, Result, make_place};` and `pub use miniserde::{de::Deserialize, ser::Serialize};` expose the original traits and types without importing upstream derives. Keep Midi derives at the crate root. Miniserde remains **transitive**; there is no new parser or conversion layer. Defer this until the pilot proves parity: the baseline uses miniserde’s existing public paths, while the facade commits Midiserde to supporting these public paths. ([Current exports](../../midiserde/src/lib.rs#L41), [runtime dependency](../../midiserde/Cargo.toml#L15))

For a dependency renamed `midi`, use `Runtime::midi().mini_path("::midi::protocol").midi_path("::midi")`. Give derives a matching proposed container override `#[mini(crate = "::midi")]` (default `::midiserde`). Qualify **every** emitted protocol reference, including bounds, fallback impls and `::midi::protocol::make_place!(Place)`; resolve flatten and built-in helpers from `::midi`, preserving caller-supplied paths. Re-export the original macro: its `$crate` still resolves to miniserde inside the expansion, while `Place` is defined locally. Never spell `__private` in generated code. Migrate handwritten XML, tasks, perf, mocks and examples before dropping their direct imports. ([Macro expansion](https://docs.rs/miniserde/0.1.46/src/miniserde/place.rs.html#25-38), [current derive paths](../../derive/src/de.rs#L418))

**Acceptance test, not yet run.** Outside either workspace, create a fresh crate whose only normal dependency is renamed Midiserde, with no direct miniserde dependency of any kind. Use `midiserde_codegen` only as a build dependency. Round-trip a generated tagged model and a derived flattened model through `midi::protocol::json`, and compile a local `make_place!` visitor. Repeat generated-only with Midi macros disabled. Run `cargo test` and `cargo tree -e normal -i miniserde`; require one protocol instance reached through Midiserde, with no direct edge from the fixture.

### A second frontend must not inherit VIM’s schema assumptions

Keep **storage composition, allowed subtype sets and recursive value references** as different graphs. Reject inheritance cycles, ambiguous multiple-parent intersections and unsupported unions with schema locations. After pruning/representation selection, include embedded parent edges in the by-value size graph; exclude indirections such as `Vec` and `Box`. Break cycles deterministically and recheck, including finite defaults. VIM’s current cycle pass traces direct references, not implicit parent storage; this is a generalization risk, not a demonstrated failure of the current corpus. A tree interval works for a single rooted hierarchy; overlapping families need explicit membership. ([V/vim_build/src/vim_model/cycles.rs:9–41,67–115](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_build/src/vim_model/cycles.rs#L9), [struct_order.rs:6–90](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_build/src/vim_model/struct_order.rs#L6), [rs_emitter/defaults.rs:129–167](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_build/src/rs_emitter/defaults.rs#L129))

For NSX, a frontend could register `Family::new("Expression").tag("resource_type")` with an object arm for `NestedExpression`, using a closed local enum and embedded common fields, no `Any`, `_value`, VIM casts or pruning. `Group.expression` is a list; `NestedExpression.expressions` is a different key with different constraints. Its documented allowed child kinds, alternation and condition limits require a domain validator, not a recursive “all reachable types” test. Keep read-only metadata and PUT `_revision` rules in separate write views. No tag-first guarantee follows from a documentation example; use the buffered path or decline that input contract until verified. **“Twice VIM” is an unverified sizing hypothesis.** Obtain a pinned export, count models, wrappers, depth, aliases and slots, and test valid and invalid examples before predicting feasibility. ([NSX 9.1.2 Group](https://developer.broadcom.com/xapis/nsx-t-data-center-rest-api/9.1.2/types_Group.html), [NestedExpression](https://developer.broadcom.com/xapis/nsx-t-data-center-rest-api/9.1.2/types_NestedExpression.html), [scope of the census](../research_notes/Midiserde%20for%20generated%20JSON%20bindings/scale.md))

### Source volume sets the experiment, not the result

The appendix counts **9,967 schemas**, not 9,967 emitted models. Subtract 648 enums, `Any`, 1,191 requests, 4,150 wrappers and 1,228 skipped descendants: **2,749 models** remain. Their 9,711 own fields become 13,888 flat slots. Per-model codec blocks occupy 13,936,143 of 30,613,155 bytes in the default type-module source corpus (45.5%); this excludes managed-object requests and is neither expanded code nor binary size. The 8,127-entry registry, 307 traits and 4,480 trait implementations are distinct costs. Replacing a printer with a library does not itself remove that output. ([Source census and counting method](../research_notes/Midiserde%20for%20generated%20JSON%20bindings/scale.md), [V/vim_rs/src/types/structs.rs:384389–384414](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/types/structs.rs#L384389), [deserialize.rs:12482–23324](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/types/deserialize.rs#L12482), [traits.rs:10–52](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/types/traits.rs#L10))

For local field count `fᵢ` and retained descendants `dᵢ`, flat slot volume is `Σ fᵢ(1+dᵢ)`. A one-field chain costs `n(n+1)/2` slots; spelling every parent access can make path segments cubic. Compare **A**, the proposed flat baseline, with **B**, derive on untagged parent bodies (boxed edges and potentially quadratic repeated `accepts_key` probes), and **C**, typed local builders with embedded parent state, one-pass parent fallback and only the dispatcher erased. C trades duplicate source for deeper routing, larger state or more indirection. Avoid raw offsets and an erased JSON value per field. Prefer A unless evidence favors C; selectively share large, frequently inherited bases if necessary.

Keep small field matches independent of family lookup. Hold tag→ID→factory semantics fixed while comparing `match`, sorted slice and PHF on hits, misses and shared prefixes. Keep VIM’s PHF until measured; validate alias equivalence before sharing schema-name and wire tables. A global function-pointer table can retain otherwise unused code, so compare a static leaf consumer to an opaque dynamic root and try family partitions. Measure the cast matrix independently. ([V/vim_build/src/rs_emitter/deser.rs:205–299](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_build/src/rs_emitter/deser.rs#L205), [trait_emitter.rs:358–405](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_build/src/rs_emitter/trait_emitter.rs#L358), [benchmark alternatives](../research_notes/Midiserde%20for%20generated%20JSON%20bindings/scale.md))

### Adoption gates and rollback points

**Gate A — freeze behavior, then extract.** Capture golden raw inputs and explicit expected values before refactoring. Run baseline and candidate separately; compare concrete identity, fields, extras including number variants, omission, key sequence where contractual, and error category. Keep intentional strict-policy differences separate from compatibility tests. Freeze derive expansions, warnings, compile-fail output, generics, adapter/default and flatten behavior before moving code to core. Build macro-free and renamed-dependency `OUT_DIR` consumers, and an offline consumer without a host dependency. Check the existing MSRV, isolated feature and wasm lanes, oldest/newest supported target versions and `cargo tree -e features`. Fail if regeneration drifts. ([M/.github/workflows/ci.yml:45–110](../../.github/workflows/ci.yml#L45), [M/midiserde/tests/flatten.rs:274–301](../../midiserde/tests/flatten.rs#L274), [compiletest.rs:11–70](../../midiserde/tests/compiletest.rs#L11))

**Gate B — migrate narrow slices.** Start with private Hello fixtures and one borrowed request writer; then `KeyValue` attached/detached, open enums and ordinary optional fields. Follow with E1000/Vrdma and `VirtualDisk`, then dynamic objects, value envelopes and arrays. Leave pruned `MethodFault`/`Event`, task replay, binary corrections and SOAP-sensitive adapters until last. Regenerate from `vim_build` in an isolated output tree, never hand-edit generated bindings. Retain the old emitter for unported shapes and roll back a failing slice by reverting the generator selection and regenerating. Qualify the portable `Node` case independently so VIM compatibility does not become a prerequisite for other generators. ([V/vim_build/src/generator.rs:142–165,239–251](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_build/src/generator.rs#L142), [V/vim_rs/src/core/client.rs:1785–1871](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/core/client.rs#L1785))

**Gate C — test feature unions and public users.** From `vim_rs/`, run the applicable offline `serde_test`, `integration_test` local fixtures, `vim_any_downcast`, mock task and perf cases under default, `--no-default-features`, `defaults`, `perf`, `xml`, `vcsim_compat` and combinations. `default-client` changes HTTP construction; `defaults` changes model construction. Run XML event and simulator regressions with their features, add JSON event fixtures, compile all features including `perf-chrono`/`perf-polars`, no-default TLS, downstream mock, examples, macros and MCP scaffold. Keep live endpoint checks separate. Inspect generated wire values: existing array tests and benchmark literals use snake_case where the reader accepts `macAddress` and friends; length or `unwrap()` alone can time skipped work. ([V/vim_rs/tests/serde_test.rs:190–239](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/tests/serde_test.rs#L190), [tests/events_test.rs:1–6](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/tests/events_test.rs#L1), [tests/task_tracker_integration.rs:178–246](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/tests/task_tracker_integration.rs#L178), [benches/miniserde_bench.rs:83–92,131–140](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/benches/miniserde_bench.rs#L83), [src/types/structs.rs:385248–385269](https://github.com/noclue/vim_rs/blob/1a6bd82012a0146f1b510e5e1fa20439e48fc8ac/vim_rs/src/types/structs.rs#L385248))

**Gate D — require comparable measurements.** Seed synthetic chains, stars, balanced trees and sparse wide records. Sweep 128–8,192 models at fixed shape, depth 1–64, widths through 166 and 256, wrapper diversity and 8–8,127 tags, then run a VIM subset and full snapshot. Pin compiler, lock, target, jobs, LTO, debug and hardware; isolate build directories. Measure generation, expanded tokens, clean check/dev/release link, no-op and leaf/base edits, peak RSS and stripped text plus read-only data. Separate dependency cost and run at least five interleaved clean repeats with medians and dispersion. Measure direct, dynamic, pruned and buffered encode/decode separately, sparse/dense arrays and late prefixes, reporting latency, throughput, allocations and live bytes. Use small-stack and Miri checks for new traversal paths. **Provisional review triggers**, not results: zero unexplained semantic changes; investigate over 2.2× tokens per fixed-shape doubling or over 10% regression in build, RSS, size or tag-first throughput. Require roughly 20% improvement in a limiting metric before taking on a more complex backend. Recalibrate against CI noise. ([Experiment design](../research_notes/Midiserde%20for%20generated%20JSON%20bindings/scale.md), [M/midiserde/benches/flatten_vs_serde.rs:84–131](../../midiserde/benches/flatten_vs_serde.rs#L84))

## Conclusion

The first release decision should turn on whether **one declared body can serve a concrete decoder and a registry without duplicating construction or changing a consumer’s result**. `KeyValue` makes that property easy to audit; the late-tag disk and an XML-enabled pruned fault expose where the property stops being enough. If those boundaries stay explicit, a VIM compatibility adapter can remain indefinitely without forcing an unrelated generator to inherit VIM’s assumptions. The next investment then follows evidence: ordered replay if real producers require it, shared parent code if compilation demands it, or neither if the simpler emitter meets the contract.
