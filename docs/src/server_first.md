# What happens when the server ships first?

Monday's SDK knows `queued` and `done`. Friday the server adds `paused` and a `retry` object. The compiled Monday client still reads the response:

```json
{"jobId":42,"state":"paused","retry":{"afterSeconds":30}}
```

The application gets a typed id, sees the new state as text, and can inspect `retry` from the captured map. Editing `note` and writing the job back keeps the future data. This is a local round trip, not a recommendation to echo arbitrary response fields in requests.

```rust
{{#include ../../codegen-tests/offline/app/tests/payloads.rs}}
```

Regenerate the SDK with `Paused` as a known variant and `retry` as a field. Friday's value is then `State::Paused`, and `retry` is no longer in the capture map. A Saturday state the new SDK has never seen still falls through to `Other`.

```rust
{{#include ../../codegen-tests/offline/app-next/tests/upgraded.rs}}
```

Mapping two fields to `jobId` fails in the generator, before it replaces a good file. The diagnostic code is `MCG001`. Wording can change. The code, the model, the direction, and the two field sites do not.

To compare derived and generated JSON, run the allocation counter. It reports heap operations and requested bytes per document, not retained memory:

```sh
cargo run --release --manifest-path codegen-tests/alloc/Cargo.toml
```

Three batches of 1,000 identical operations must agree. An empty loop reports zero. A controlled allocate-and-grow checks that both counters move.
