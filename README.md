# Piplo

Piplo is a Rust desktop companion in development, targeting Apple Silicon macOS 14+ with portable session logic and an offline-first design.

## Try the offline demo

```sh
cargo run -p piplo-cli -- demo
```

Type `Find the December report` to see a proposed target and simulated highlight. Type `cancel` to stop, or `another` and then `choose 2` to preview the draft instead. Type `approve` to dispatch and verify a simulated highlight and `quit` to leave. The demo uses no account, network, model download, microphone, capture, or OS permissions. Rust dependencies are needed to build it the first time.

```sh
cargo run --locked -p piplo-cli -- replay crates/piplo-fixtures/fixtures/desktop.jsonl
cargo run --release --locked -p piplo-cli -- bench
```

Replay emits deterministic JSONL; the benchmark emits a JSON object with measurements and queue bounds. See [architecture](docs/architecture.md), [benchmarks](docs/benchmarks.md) and [phase status](docs/status.md).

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
