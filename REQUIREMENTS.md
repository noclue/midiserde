## Testing

- `cargo test -p midiserde` — runs tests for default features (macros). Base64/chrono tests are stubbed.
- `cargo test -p midiserde --features full` — runs all tests including base64 and chrono.

## Feature overview

| Feature | Status | Notes |
|---------|--------|-------|
| `#[mini(default)]` | ✅ | |
| `#[mini(rename = "...")]` | ✅ | |
| `#[mini(skip)]` / `#[mini(skip_serializing)]` / `#[mini(skip_deserializing)]` | ✅ | Serde-compatible field skip |
| `#[mini(with = "...")]` | ✅ | + `midiserde::with_base64` |
| `from_value` / `replay_value_to_visitor` | ✅ | Two-stage deserialization |
| `to_serde_value` | ⏳ | Needs optional `serde_json` |
| `#[mini(skip_serializing_if = "...")]` | ✅ | Call predicate to skip serializing |
| `#[mini(flatten)]` | ✅ | Factor out structs + capture unknown (HashMap) |
| `#[mini(tag = "...")]` | ⏳ | Discriminated unions |
| `midiserde_codegen` | ⏳ | Programmatic code generation |