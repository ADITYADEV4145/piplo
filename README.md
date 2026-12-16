# Piplo

Piplo is a Rust desktop companion in development, targeting Apple Silicon macOS 14+ with portable session logic and an offline-first design.

## Try the Mac companion

On Apple Silicon macOS 14 or later:

```sh
cargo run -p piplo-desktop
```

Choose **Piplo → Ask…** in the menu bar or press **Control–Shift–Space**. Type `Find the December report` and press Return. The proposal appears with an outline in a separate synthetic desktop window. Choose **Verify** (Command–Return) to approve the mock highlight and verify the fixture result, or **Stop** (Escape) to discard it. The menu's **Settings** submenu shows available Ask shortcuts and the global Stop status; **Diagnostics** can hold a planner reply for 10 seconds.

The companion is a labeled offline demo. It doesn't inspect or change any other app, use the microphone, or request Accessibility or Screen Recording access. See the [P01 verification checklist](docs/p01-mac-verification.md).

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
