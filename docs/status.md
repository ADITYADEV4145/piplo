# Phase status

## Hands-free Call mode

`piplo-desktop --call` supports hands-free app launch/switch/quit, HTTPS browsing and search, Finder folders, foreground inspection, scoped TextEdit insertion, and the existing report fixture. Mutations require one-turn spoken approval and independent readback before success is announced. Offline is the default: dictation prefers Apple on-device Speech, with optional Moonshine weights as a fallback. The optional P05 model remains scoped to report selection. Apple voice-processing I/O keeps the mic open during replies when available; the UI identifies gated fallback. `--mic-check` reports capture levels, voice boundaries, and local transcripts without performing desktop actions. The reported Mac run fell back after Core Audio error `-10875`; the cause of the missing transcript has not been verified. Follow the [Mac checklist](call-mac-verification.md) to verify physical capture and desktop actions.

The [Skydive-style voice preview](skydive-preview.md) starts a continuous OpenAI Realtime call in one gesture, shares the display if Screen Recording was granted, and reconnects after a drop. It shows GPT-4o transcription and delegates desktop tasks to a bounded Responses computer-use loop with full-resolution screenshots, scoped native input, and spoken confirmation for sensitive effects. It can start planning at the end-of-speech commit but still waits for the final transcript before dispatch.

## P08 — Performance, reliability and release

1. **Suite:** 42 portable oracle-checked scenarios, each run 30 times under saved seeds. All 1,260 trials matched expectations, including 450 expected denials or abstentions. Offline model inference and actual speech are not represented by the deterministic/text fixtures.
2. **Environment:** [Raw results and methods](benchmarks.md) identify the Linux replay host. Native timings, thermal state, memory and device evidence remain pending. Provider transport results are separate from both sets.
3. **Profiling:** Source review and prior model load probes only. Linux performance counters were unavailable; profiling native copies, AX waits and remote context remains open.
4. **Reliability:** 1,000/1,000 reducer interruptions passed, with zero late fixture dispatches. Offline suite tracing was clean. Native effect-boundary, OS fault and 60-minute soak tests remain pending.
5. **Packaging:** The Rust packager targets macOS 14+ arm64, includes synthetic reports and [third-party notices](../THIRD-PARTY-NOTICES.md), and emits an unsigned archive, checksum and version metadata. [Hosted CI](https://github.com/ADITYADEV4145/piplo/actions/runs/49788300513) passed archive inspection, the headless lifecycle smoke test and the dependency checks. Signing, redistribution clearance and interactive install and upgrade remain open.
6. **Release:** [Release matrix](p08-release-verification.md) separates portable success, local Mac qualification and blocked public distribution. Piplo is dual-licensed under MIT OR Apache-2.0. Next: run the remaining gates on a clean Apple Silicon Mac before considering a release.

## P07 — Editable local workflows and verified report demo

1. **Files:** Scoped directory descriptors, simple report names, no symlink leaf traversal, bounded reads, unique date ordering, no-overwrite draft publication, and exact readback. The demo uses bundled synthetic reports.
2. **Journeys:** The native hero guides the user to the approval control, verifies the fixture filter and Drive open, then hands back to the reviewed background comparison. Background mode checks the frontmost TextEdit identity across publication and can explicitly reveal the result in Finder after writing. Physical Finder/TextEdit behavior is pending.
3. **Hero:** The runnable offline journey supports narrowing to latency and accuracy and choosing a table before approval. It preserves absent metrics and source units, links selected sources and shows a full replacement diff for revisions.
4. **Teach:** The experimental CLI supports semantic review, naming, versioned SQLite storage, edit/delete, non-writing dry run, and one freshly approved, independently verified write per replay. It stores no capture or approval.
5. **User control:** The key-free demo shows durable bundled source links, outgoing path, approval, cancellation, and verified receipt in text. Native background work has an inactive menu-bar status item and Stop. Undo removes only the unchanged draft associated with the live receipt; earlier drafts are preserved. No real recording or visual verification was performed.

See [P07 verification](p07-workflow-verification.md) for the offline demo and physical macOS gate. Real Hybrid inference remains unavailable without authorized credentials.

## P06 — Scoped provider routing and budget controls

1. **Contracts:** Jev 1.14 and GPT-5.4 Responses use bounded, typed candidate choices. OpenAI image input exists at the boundary but neither profile interface sends images. GPT-6 Luna Decisions is a text-only fixture comparison and cannot be called live.
2. **Privacy:** The terminal fixture and native voice/text fixture start Offline. Both show the destination, outgoing request and labels, and require a separate Send. Provider choices must pass local policy and a separate Approve. Credentials come from macOS Keychain; TLS destinations are fixed, redirects and proxies disabled, and errors redacted. There is no outbound audio path.
3. **Routing:** Exact commands bypass transport in all profiles. Native Hybrid explicitly opts into Jev for ambiguous report selection; native Cloud uses OpenAI. Offline can use opt-in Qwen3-4B. No route silently falls back to another provider. Stop or a context change drops the active async request and invalidates late results. OpenAI proposals require a complete terminal stream event.
4. **Costs:** Live entry points use SQLite with atomic daily admission across processes and restarts. Pending reservations after a crash count against the day’s cap. The ledger separates provider charges, estimates and verified completions by unit. These are local, not account-wide, limits.
5. **Evaluation:** The Rust runner compares identical synthetic tasks across deterministic-only, Offline without weights, direct OpenAI replay, Hybrid/Jev replay, Luna Decisions replay and the opt-in qualified Offline Qwen3-4B route. Provider replays measure fixture parsing, budgeting and verified readback, not live quality or latency.

**Evidence and remaining work:** On an M4 Pro with macOS 26.5, the OpenAI terminal smoke test verified a highlight (962,500 nano-USD). Jev timed out in Piplo; a separate direct request returned HTTP 401. The loopback regression verifies prompt 401 handling and zero-charge accounting, not the cause of the live timeout. See [P06 verification](p06-cloud-verification.md). Physical Mac UI and a successful live Jev run remain pending.

## P05 — Offline deterministic planner and opt-in local metadata

1. **Interfaces and routing:** `piplo-models` defines deadline, cancellation, modality, provenance, size and memory limits, plus typed decision, grounding, planning and optional answer interfaces. The desktop voice/text fixture resolves known commands locally. With explicit opt-in, unresolved find/open/show requests go to one local worker; a typed selection goes through the local planner and requires separate approval. Ordinary desktop and voice launches remain deterministic.
2. **Model:** Qwen3-4B Q4_K_M passed the final Linux metadata gate: 24/25 required targets, 22/22 paraphrases, and zero wrong selections on the fresh 38-case split. The earlier configurations did not qualify. Qwen3-VL abstained on both full-title probe cases and stays disabled. The qualified model is CPU-only; native runtime performance and memory remain pending.
3. **Management:** Manifests pin the source, revision, runtime, license, file sizes and SHA-256 hashes. The explicit installer provides HTTPS resume, local import, verification, repair, atomic activation and removal. The runtime never downloads. `piplo-cli offline` labels its deterministic limits.
4. **Admission:** The planner binds one proposal to a scope, revision, generation and deadline, validates candidates, and requires independent semantic admission. Exact ambiguity, unknown IDs and stale or revoked approvals fail closed. Full-title probes rank candidate labels and a separate abstention option without parsing generated text. The CLI fixture supports two exact commands with separate approvals and rejects an approval after state changes.
5. **Lifecycle:** The native worker reuses a loaded model, unloads after 60 s idle, and revokes pending model work under native memory pressure, Stop, speech onset or window loss. Machines below the 16 GiB admission floor and failed loads visibly fall back to deterministic mode. This does not make a process-wide OS kill recoverable.

**Linux model evidence:** Intel Xeon, x86-64, 8 logical CPUs. After import, a network namespace denied outbound networking, and `strace -f -e trace=%network` recorded zero network syscalls (including DNS socket attempts) through both evaluations and the multi-step demo. No model action dispatched. The [verification notes](p05-local-verification.md) record the raw VL tokens, development and held-out results, timings, and memory.

**Next: P06.** The opt-in metadata path is the P05 delivery. Keep vision disabled pending independent qualification and preprocessing parity. The disconnected physical Mac, UI, speech contention, native memory pressure and latency checklist remains pending.

## P04 — Local voice and mid-task corrections

1. **Capture:** Added `piplo-audio` and `piplo-speech`. The isolated Mac fixture defaults to hold-to-talk, with opt-in session listening, visible End and Stop controls, idle cutoff, and an on-window microphone indicator. AVFoundation checks permission; CPAL probes the default device's format. A device/format change, overflow, sleep, or loss of key-window focus fails closed rather than silently reconnecting. Physical-device checks remain pending.
2. **Audio:** Bounded, preallocated SPSC PCM queue, allocation-free downmix in the input callback, overflow accounting, monotonic timestamps, 16 kHz conversion, and a local waveform. Queued audio is discarded on Stop; in-flight decoding can finish but its result is discarded. No microphone audio is written to disk.
3. **Recognizer:** CPU Moonshine Tiny runs locally with separately obtained MIT English weights. It re-decodes bounded prefixes, not an incremental model; no text is substituted on failure. A short endpoint is accepted only for a complete command. Incomplete candidates keep their audio through a pause so a later endpoint can re-decode it; resumed speech invalidates older replies. Typed commands are available without weights. Selected dependencies require Rust 1.95.0, up from 1.94.1. The [Parakeet CPU comparison](../crates/piplo-speech/parakeet-comparison/README.md) scored 16/26 WER and 4/7 intent on the same clips; Parakeet is not a desktop dependency.
4. **Interruption:** Probable speech pauses work before recognition; only a clear committed command can supersede it. Partials are candidate hints, not dispatch authorization. Keyboard takeover and the small acoustic detector for standalone “Stop” bypass the planner and general recognizer. It compares spectral patterns for the entire short utterance instead of matching a transcript substring. It is calibrated on synthetic English only; use Escape if it misses. Dictated or quoted controls are not dispatched.
5. **Parser and evaluation:** Implemented scoped fixture commands, a short-lived selection, and clarification between December/November. The checked-in corpus is synthetic with noise, pauses, similar names, and multiple synthetic voices; its coverage is not representative of human accents. See the [corpus metadata](../crates/piplo-speech/clips/README.md) for the planned Indian English evaluation. No TTS at runtime.

**Local checks:** Linux x86_64, Intel Xeon, Rust 1.95.0. Formatting, locked workspace Clippy with warnings denied, locked workspace tests (50 passed), locked release build, Apple Silicon cross-target Clippy at macOS 14.0, and whitespace checks passed. The workspace tests include P03 regressions and 20 deterministic correction trials with dispatch before/after interruption, cross-window rejection, and post-cancel replay. They are not 20 physical voice/device trials.

**Synthetic audio measurements:** `cargo run -p piplo-speech --release --locked --example measure -- "$PIPLO_MOONSHINE_DIR"`. WER **1/26**, intent **7/7**, wrong target **0/5**, false stops **0/6**, missed stops **0/1**. Both prior failing clips now dispatch correctly: `correction` opens November and `pause` shows December. Cold load **132 ms**; first-partial p95 **1,039 ms** from clip start; warm last-voiced-to-dispatch p95 **277 ms** on all five target clips; general recognizer Stop **217 ms** and independent lexical Stop **180 ms**. The replay reconstructs sample time and includes 180 ms endpointing (120 ms after a resumed utterance), actual inference and portable dispatch. It excludes native UI/audio buffering and manual release; this is not a native timing result.

**Saturated planner:** In 20 held-worker trials, a real bounded channel held one in-flight and one queued plan, and refused an additional submission. Replayed lexical Stop bypassed the queue (p95 **180 ms** from last voiced sample; p95 **57 ns** for the reducer call). All **40** queued or in-flight replies were rejected after Stop; none dispatched.

**Mac evidence:** Hosted Ubuntu/macOS compile, test and release link results are on the phase commit checks. Physical microphone permission, hot-swap, Bluetooth, sleep, spoken interruption and timing still need a real Mac; the UI is visually unverified. See the [runnable Mac checklist](p04-mac-verification.md). P05 should retain independent cancellation and keep voice out of P03’s approval boundary.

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

**Next entry point:** P01 — Native companion and interruption. Rerun the regression cases first and review pending Mac evidence. Keep control separate from the planner, preserve explicit approval and readback, and add native APIs only in macOS-specific code.
