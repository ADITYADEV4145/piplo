# Phase status

## P03 — Verified actions and safe recovery

**Implemented:** the seven typed fixture operations, blocked-category policy, one-shot approval, identity after reorder, real AXObserver notification wakeups with polling fallback, bounded retry, and guarded undo. The AppKit fixture offers default permission-free semantic dispatch, opt-in foreground Drive with window-local clicks, and a separate AX-only background route for the filter/open/undo journey. Only the isolated fixture can be changed, and Guide remains read-only.

**Local gates:** Linux 6.8.0 x86_64 and Rust 1.94.1. The 36 existing tests passed before the follow-up. `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo test --workspace --locked` (41 tests), `cargo build --workspace --release --locked`, `git diff --check` and `MACOSX_DEPLOYMENT_TARGET=14.0 cargo clippy --workspace --all-targets --locked --target aarch64-apple-darwin -- -D warnings` passed. Fault fixtures cover cancellation including deferred delivery, generation and window mismatches, duplicate delivery and ACK, delayed and missing ACK, changed focus, revoked permission, takeover, lying success, wrong document identity and guarded undo. The tests count mutations and explicitly check that the out-of-scope fixture stays unchanged.

**Native CI:** See the phase commit checks for Apple Silicon `macos-15` compile, tests and linked release build. Cross-target local Clippy is compile-time evidence only.

**Pending on a real Mac:** window launch, Drive hit-check and physical takeover, background AX delivery and permission revocation, notification wake versus fallback, sleep, ambiguity, undo, 30 seeded runs and native timings. The UI was not visually verified. See the [P03 Mac checklist](p03-mac-verification.md) for commands and measurement boundaries.

**Next entry point:** P04 — Streaming voice and mid-task corrections. Route spoken Stop to the same independent cancellation authority; keep typed/voice requests ineligible to bypass one-shot approval.

## P02 — Live desktop perception and Guide mode

**Implemented:** a portable `piplo-perception` crate; read-only scoped AX observations off the UI thread; one click-through live outline that follows fresh matches; an isolated native report fixture with reorder, rename, duplicate, secure input, and transient dialog; and optional ScreenCaptureKit region inspection. Ask remains permission-free. Accessibility and Screen Recording are requested independently and on demand. Optional capture requires macOS 14.2+ to explicitly exclude child windows; AX Guide remains available on macOS 14.0+.

**Local gates:** On Linux 6.8.0 x86_64 with Rust 1.94.1, the 20 baseline regressions passed before edits. `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo test --workspace --locked` (25 tests), `cargo build --workspace --release --locked`, and `git diff --check` passed. Regressions cover mixed fractional scales/negative origins, reorder and rename, duplicate/secure/out-of-scope controls, pending-frame invalidation, crop deduplication, and bounded bytes. Source audit found no AX action, AX mutation, or CGEvent injection call.

**Native build/test evidence:** `MACOSX_DEPLOYMENT_TARGET=14.0 cargo clippy --workspace --all-targets --locked --target aarch64-apple-darwin -- -D warnings` passed on Linux. The Apple Silicon `macos-15` workflow independently builds, links, and tests the native target; see the phase commit checks for the hosted result.

**Pending real-Mac evidence:** interactive fixture, AX notifications and permission revocation, mixed displays and overlay occlusion, capture isolation with an in-flight window switch, observed zero injected input, elapsed capture/outline measurements, idle CPU, and native queue measurements. The GUI was not visually verified. Follow the [P02 Mac checklist](p02-mac-verification.md); Linux fixture results are not native or live-provider results. The optional pixel path validates crops and deduplicates regions; labels and outline placement come from AX, not OCR.

**Next entry point:** P03 — Verified actions and safe recovery. Keep Guide read-only and preserve scope, fresh observation and explicit approval as distinct from permission to dispatch.

## P01 — Native companion and interruption

**Implemented:** `cargo run -p piplo-desktop` builds a macOS-only menu-bar companion. The objc2/AppKit pill uses native text and buttons, system text styles, Core Animation transforms, an accessible Demo state, and separate click-through synthetic highlights. It exposes Ask, disabled Guide with an explanation, Stop, Settings, Diagnostics, and Quit. Ask shortcuts are remappable presets with conflict detection; Stop is available in the panel, in the menu, via Escape, and via a global shortcut when registration succeeds. The held-worker diagnostic allows a new command to complete before the obsolete reply returns.

**Portable evidence:** The 15 P00 regressions passed before the change. On Ubuntu 22.04.5 LTS x86_64 and Rust 1.94.1, the workspace passed `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo test --workspace --locked` (20 tests), `cargo build --workspace --release --locked`, and `git diff --check`. Desktop launch on Linux reported macOS was required and pointed to the P00 CLI. The controller tests cover preview/verification, stop/reopen with a held job, obsolete replies, timeout, shutdown, and refresh-aware frame statistics.

**Native build/test evidence:** `MACOSX_DEPLOYMENT_TARGET=14.0 cargo clippy --workspace --all-targets --locked --target aarch64-apple-darwin -- -D warnings` passed on Linux as a cross-target type/lint check, not a linked build. The [GitHub Actions workflow](../.github/workflows/ci.yml) runs native tests (including panel geometry and shortcut definitions) and links a release build on the Apple Silicon `macos-15` runner with deployment target 14.0. See the commit checks for hosted results.

**Pending real-Mac evidence:** the 100-cycle, keyboard-only, focus restoration, fullscreen Spaces, multiple displays, theme/accessibility, sleep/lock and held-planner checks; shortcut-to-visible p95, missed displayed frames, physical Stop timing, and screenshots. The GUI was not visually verified. See the [runnable Mac verification checklist](p01-mac-verification.md). There is no capture, microphone, live provider, or privileged action to test in P01.

**Next entry point:** P02 — Live desktop perception and Guide mode. Review pending P01 evidence and rerun relevant regressions. Preserve the main-thread direct Stop path and separate the click-through presentation from live perception.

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
