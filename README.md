# Piplo

Piplo is a Rust desktop companion in development, targeting Apple Silicon macOS 14+ with portable session logic and an offline-first design.

## Try the Mac companion

On Apple Silicon macOS 14 or later:

```sh
cargo run -p piplo-desktop
```

Choose **Piplo → Ask…** in the menu bar or press **Control–Shift–Space**. Type `Find the December report` and press Return. The proposal appears with an outline in a separate synthetic desktop window. Choose **Verify** (Command–Return) to approve the mock highlight and verify the fixture result, or **Stop** (Escape) to discard it. The menu's **Settings** submenu shows available Ask shortcuts and the global Stop status; **Diagnostics** can hold a planner reply for 10 seconds.

Ask remains a permission-free offline demo. **Guide focused window…** is a separate, read-only mode. Start the controlled report fixture in a second terminal, focus its window, choose Guide, and type `Show me the December report`:

```sh
cargo run -p piplo-desktop -- --guide-fixture
```

Grant Accessibility when you first choose Guide, then refocus the fixture and choose Guide again. **Reorder** should move the outline; **Rename** should clear it. Guide does not click or type. Optional **Diagnostics → Inspect outlined region** asks for Screen Recording and samples just the selected window on macOS 14.2 or later; visual capture is not needed to follow accessible labels. See the [P02 verification checklist](docs/p02-mac-verification.md).

## Try the verified action fixture

On Apple Silicon, try P03's isolated action window:

```sh
cargo run --locked -p piplo-desktop -- --action-fixture
```

Type `Filter reports to December and open the latest draft`. Approve the filter, then approve the proposed draft. The fixture reorders its rows and verifies document **#12** from the resulting view. Use **Toggle tie** before a request to test ambiguity, or **Stop** / Escape to revoke the pending step. Add `--foreground-drive` after `--action-fixture` to opt into a confirmed click inside the fixture, or `--background-ax` to use only Accessibility for dispatch. No other app is changed. See the [P03 Mac checklist](docs/p03-mac-verification.md).

## Try the local voice fixture

On Apple Silicon macOS, run `cargo run --release --locked -p piplo-desktop -- --voice-fixture`.
Typed commands work without a model. For voice, follow the [P04 model setup and Mac checklist](docs/p04-mac-verification.md).
The microphone starts only on request, and the fixture can change only its own report display.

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

## Local release candidate

Run `cargo run --release --locked -p xtask -- bench` for the portable release suite. On Apple Silicon macOS, build a local unsigned app with `cargo run --release --locked -p xtask -- package "$HOME/Piplo-local-rc"` (use a new output directory).

See the [release decision, install checklist and notes](docs/p08-release-verification.md), [supported applications](docs/supported-applications.md), [privacy policy](PRIVACY.md), [security reporting](SECURITY.md), and [contribution guide](CONTRIBUTING.md). Physical Mac and signing gates are not qualified; this is not a public release.

## Development

Install [Rustup](https://rustup.rs/). This workspace selects Rust 1.95.0 and has no platform-specific prerequisites for the portable checks.

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo build --workspace --release --locked
```

## License

Copyright © 2026 Aditya. Piplo is dual-licensed under the [MIT License](LICENSE-MIT) or the [Apache License, Version 2.0](LICENSE-APACHE), at your option.

Third-party dependencies and model weights retain their own terms. See [third-party notices](THIRD-PARTY-NOTICES.md). The unsigned app is for local evaluation; see the [release matrix](docs/p08-release-verification.md) for public distribution readiness.
