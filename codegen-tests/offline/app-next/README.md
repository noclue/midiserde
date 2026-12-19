# Upgraded application

Same payloads against the regenerated SDK. Friday's `paused` is `State::Paused` and `retry` is a field. Saturday's new state still lands in `Other`.

```sh
cargo test --manifest-path codegen-tests/offline/app-next/Cargo.toml
```
