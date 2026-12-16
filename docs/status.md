# Phase status

## P00 — Foundation and working vertical slice

**Implemented:** portable Rust workspace, deterministic session reducer with scoped approval and verification, bounded latest-only observations, generation invalidation, synthetic desktop and held-worker scenarios, JSONL replay, release benchmark, terminal demo and CI configuration. See [architecture](architecture.md) for attachment points and [benchmarks](benchmarks.md) for the baseline.

**Verified locally:** Ubuntu 22.04.5 LTS (x86_64, Linux 6.8.0-1060-aws, 8-vCPU Intel Xeon VM), Rust 1.94.1.

| Command or check | Observed result |
| --- | --- |
| `cargo fmt --all -- --check` | Passed |
| `cargo clippy --workspace --all-targets --locked -- -D warnings` | Passed |
| `cargo test --workspace --locked` | 15 tests passed (3 CLI, 3 core, 3 fixture, 6 runtime) |
| `cargo build --workspace --release --locked` | Release build passed |
| `git diff --check` | No whitespace errors |
| `cargo run -p piplo-cli -- demo` | Proposed #1, rendered a preview, canceled with nothing left to approve, then chose and verified #2 |
| `cargo run --locked -p piplo-cli -- replay crates/piplo-fixtures/fixtures/desktop.jsonl` | Two runs produced byte-identical 19-line traces; movement caused replan, duplicates prompted clarification, and the late canceled plan did not add a dispatch |
| `cargo run --release --locked -p piplo-cli -- bench` | All trials passed; one retained observation and at most one plan during the blocked-worker flood; zero effects after Stop |

**Pending:** local execution on Apple Silicon macOS 14+ was not available on the Linux host. No native UI, macOS permissions, physical input, live provider, or reference-device performance was tested in P00. GitHub CI is configured to run the portable tests and release build on Linux and macOS.

### Run P00 on Apple Silicon macOS 14+

From the repository root on an Apple Silicon Mac, after installing [Rustup](https://rustup.rs/):

```sh
uname -m  # expect arm64
sw_vers
rustc -vV  # expect host: aarch64-apple-darwin
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo build --workspace --release --locked
printf 'Find the December report\ncancel\napprove\nanother\nchoose 2\napprove\nquit\n' |
  cargo run --locked -p piplo-cli -- demo
cargo run --locked -p piplo-cli -- replay crates/piplo-fixtures/fixtures/desktop.jsonl
cargo run --release --locked -p piplo-cli -- bench
```

The tests verify the expected demo output and replay equality automatically. Confirm the terminal shows a preview but no dispatch for #1 after cancel, then a dispatch and verified readback for #2. Record Mac fixture output separately; it still does not measure native input-to-visible or physical Stop.

**Next entry point:** P01 — Native companion and interruption. Rerun the regression cases first and review pending Mac evidence. Keep control separate from the planner, preserve explicit approval and readback, and add native APIs only in macOS-specific code. License selection remains an owner decision.
