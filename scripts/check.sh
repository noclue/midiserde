#!/bin/sh
set -eu
cd "$(dirname "$0")/.."

cargo test --workspace --all-features
cargo test -p midiserde --no-default-features --lib --test transcode_stack
cargo test -p midiserde --no-default-features --release --test transcode_stack
cargo bench -p midiserde --bench transcode --no-run
# Checked-in generated files must match the generator.
cargo run --manifest-path codegen-tests/offline/generator/Cargo.toml -- --check
for fixture in oracle offline/generator offline/app offline/app-next interop build-script renamed scale; do
    cargo test --manifest-path "codegen-tests/$fixture/Cargo.toml"
done
cargo check -p midiserde --no-default-features --features blocking
cargo check -p midiserde --no-default-features --features ureq
cargo check -p midiserde --no-default-features --features tiny_http
# Minimums recorded in the docs. 1.78 is the oldest Cargo that reads this
# lockfile (version 4) and still builds these features. ureq 3.6 requires 1.85.
cargo +1.78.0 check -p midiserde --no-default-features --features blocking,tiny_http
cargo +1.85.0 check -p midiserde --no-default-features --features ureq
cargo test -p midiserde --features blocking,macros,base64
cargo test -p midiserde --features ureq,macros,base64
cargo test -p midiserde --features tiny_http,macros,base64
cargo check -p midiserde --target wasm32-unknown-unknown --no-default-features --features blocking
cargo +nightly miri test -p midiserde --features stream,blocking,macros,base64 --lib -- stream:: blocking::
cargo +nightly miri test -p midiserde --features macros,base64,chrono,jiff,time --test base64 --test chrono --test jiff --test time --test custom_with --test generics --test flatten
cargo clippy --workspace --all-features --all-targets -- -D warnings
