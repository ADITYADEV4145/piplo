# Contributing

Use the Rust version pinned in the repository. Keep changes scoped and describe how you verified actual effects, cancellation and readback. Add fixture regressions for scope, approval, Stop or verification changes. Use only synthetic inputs in tests and never commit credentials or model weights.

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo build --workspace --release --locked
```

Gate native changes with hosted Apple Silicon builds and label physical Mac checks separately. See the [architecture](docs/architecture.md) and [release gate](docs/p08-release-verification.md).

Unless you explicitly state otherwise, any contribution you intentionally submit for inclusion in Piplo is licensed under the [MIT License](LICENSE-MIT) OR the [Apache License, Version 2.0](LICENSE-APACHE), at the recipient's option, without additional terms or conditions.
