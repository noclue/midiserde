# Allocation comparison

Release binary. Counts `alloc`, `alloc_zeroed`, and `realloc` (full new size) per document for derived and generated JSON. Deallocations are not subtracted from those totals. Transcode cases also report peak live bytes: `alloc` adds the layout size, `dealloc` subtracts it, and `realloc` counts the new block, samples the peak, then removes the old block. After a warm-up, the live and peak counters reset, one conversion runs, and the peak is read before the result is dropped. The live counter must stay non-negative and return to zero after that drop.

```sh
cargo run --release --manifest-path codegen-tests/alloc/Cargo.toml
ALLOC_BASELINE=codegen-tests/alloc/baseline.json cargo run --release --manifest-path codegen-tests/alloc/Cargo.toml
```

The checked-in baseline is for `aarch64-apple-darwin`. Compare on that target; other hosts skip the comparison. It prints deltas for review and does not fail on them. CI runs the harness on Linux without the baseline and fails if `transcode` allocates more than the text or tree path. Generated cases are labeled as a new baseline. Reports keep both per-document counts and raw batch totals, plus absolute and percentage deltas. `derived_sparse` omits `None` fields, matching the generated sparse fixture.
