# Changelog

## Unreleased

### Breaking changes

- `#[mini(flatten = "field1, field2, ...")]` field lists are now **ignored** (previously required when combining multiple struct flattens). Existing code using field lists still compiles but the lists have no effect. Remove them at your convenience.

### Improvements

- **Streaming flatten deserialization**: Struct flatten fields are now deserialized via `FlattenMap::accepts_key` routing, eliminating the buffer-and-replay double-parse overhead. Only HashMap/BTreeMap flatten fields still use buffering.
- **Streaming flatten serialization**: Struct flatten fields are now serialized via `SerializeMapBuilder::create_ser_map`, streaming entries directly without an intermediate `Value` allocation. Each struct flatten gets its own `Box<dyn ser::Map>` storage, and the generated `next()` uses a sequential if-chain (not a loop) to satisfy the borrow checker's partial-borrow analysis. HashMap/BTreeMap flatten fields still use `to_value` + buffer iteration.
- **Multiple struct flattens**: Any number of `#[mini(flatten)]` struct fields are supported in a single parent, with no ordering constraints and no field-list annotations.
- **New public traits**: `FlattenMap<T>`, `FlattenDeserialize`, and `SerializeMapBuilder` are generated for every derived struct, enabling efficient programmatic flatten composition.
- **Compile-time validation**: At most one map (HashMap/BTreeMap) flatten field is allowed per struct; a clear error is emitted otherwise.
