# Piplo

Piplo is a Rust desktop companion in development, targeting Apple Silicon macOS 14+ with portable session logic and an offline-first design.

## Development

Install [Rustup](https://rustup.rs/). This workspace selects Rust 1.94.1 and has no platform-specific prerequisites for the portable checks.

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo build --workspace --release --locked
```

## Distribution license

The project owner has not selected a distribution license. No redistribution license is granted by this repository.
