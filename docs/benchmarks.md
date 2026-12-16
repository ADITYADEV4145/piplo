# Benchmarks

## P08 portable fixture suite v1

Run `cargo run --release --locked -p xtask -- bench`. The [frozen manifest](../benchmarks/p08-held-out-v1.tsv) has 42 scenarios across seven categories, with 30 seeded trials each. The [raw Linux JSONL](../benchmarks/p08-portable-v1-linux.jsonl) includes every timed trial and the seeded interruption totals. The manifest is separate from the product and prior model corpora, but was built alongside this harness, not evaluated by an independent blind reviewer.

The Xeon x86-64 build host (8 logical CPUs, 32 GB reported RAM, Linux 6.8.0-1060-aws, Rust 1.95.0) ran this in one release-mode process, with no explicit warmup. It used synthetic windows, files and transcripts, no weights, no provider, and no external spend. Thermal state and cache conditions were uncontrolled. A separate run in a network namespace recorded zero network syscalls under `strace -f -qq -e trace=%network`.

The suite matched 42/42 scenario oracles and 1,260/1,260 trials: 630 verified results, 270 expected abstentions, 180 corrections superseding the old choice and 180 expected denials. No unexpected failures or timeouts occurred. Oracles check geometry and scope, fixture operation lists and final state, or actual file contents and presence. Corrections use supplied text and the turn controller, not audio recognition. Offline uses the deterministic path, not local-model inference. The 1,000 replays stopped before submit (239), before plan reply (288), before approved dispatch (234), or after dispatch but before readback (239). They admitted zero effects after Stop; Stop does not reverse an already-admitted effect.

Whole-scenario fixture timings and peak RSS (2,304 KiB) do not measure presented frames, native effect latency, physical or spoken Stop, model memory, or idle CPU. The Drive delay is virtual; file timings include setup and filesystem sync. Open-ended tasks and simulated/live transport are separate from this deterministic denominator. See the [P08 release matrix](p08-release-verification.md) for native and provider evidence gaps.

## Provisional warm p95 goals

Measure on a named Apple Silicon Mac running macOS 14 or later. Record the model, OS, refresh rate, power mode, and idle and load conditions. Use development cases for tuning and a separate held-out set for final measurements. P00 does **not** establish any of these device metrics.

| Event | Target |
| --- | ---: |
| Shortcut to visible response | <50 ms |
| Physical Stop input to dispatch inhibition | <50 ms |
| Speech onset to first partial | <200 ms |
| Last voiced sample to known command dispatch | <300 ms |
| Last voiced sample to hybrid first dispatch on simple supported tasks | <750 ms |
| Last voiced sample to first complex cloud dispatch | <1.5 s |
| Idle CPU with listening disabled (one core = 100%) | <1% |
| Missed UI frames during warm interaction | <1% |

Record spoken Stop latency separately from physical Stop. Always record verified completion independently of dispatch. A fast wrong result counts as a failure.

## Timestamp boundaries

Use one monotonic timebase, or explicitly correlate timebases before taking differences.

- **Input:** shortcut or physical Stop event arrival; for voice use the captured onset and **last voiced sample** timestamps (not end-of-stream or trailing silence).
- **First partial and transcript finalization:** first partial available to the UI and the stable final transcript accepted by the router. P00 substitutes typed request submission for final transcript acceptance.
- **Proposal:** the reducer accepts a scoped result for review. **Visible feedback** is the first actually presented frame, not the proposal timestamp.
- **Dispatch:** local policy has rechecked the action and the sink admits it. For Stop, measure until subsequent effect admission is inhibited.
- **Application change:** independently observe the expected change in the target application or fixture state, not the dispatch acknowledgment.
- **Verification:** the verifier checks that readback against the expected result. Report input-to-verified latency in addition to input-to-dispatch.

p50 and p95 are nearest-rank percentiles of ascending elapsed samples (ranks `ceil(0.50 × N)` and `ceil(0.95 × N)`, one-based). Report attempted trials, failures and success rate alongside successful latencies; report wrong, canceled, rejected and timed-out cases separately rather than counting them as quick successes. Cold should be a fresh process with caches/initialization conditions recorded; warm should be a steady-state interaction after stated warm-ups. Distinguish unloaded and named under-load cases using the same timestamp boundaries.

## P00 synthetic baseline

```sh
cargo run --release --locked -p piplo-cli -- bench
```

[Raw output](../benchmarks/p00-linux-x86_64.json) from Ubuntu 22.04.5, Linux 6.8.0-1060-aws, x86_64 Intel Xeon VM (8 vCPUs), Rust 1.94.1, optimized build. The first in-process trial is labeled cold (excludes launch and setup); three warm-up trials are excluded before 31 measured trials. The synthetic pipeline auto-approves the known preview and verifies via fake state; it excludes user approval time, terminal rendering, and OS input. The stress case blocks a real planner thread, sends 10,000 observations, and times the reducer call to Stop before releasing the worker. This is *not* physical Stop input latency or end-to-end UI behavior.

| Warm synthetic metric | p50 (ns) | p95 (ns) |
| --- | ---: | ---: |
| Text submitted → proposal | 685 | 1,754 |
| Text submitted → verified fake-state readback | 885 | 2,316 |
| 10,000 observations (construction and replacement) | 858,639 | 941,255 |
| Stop reducer call → inhibition | 53 | 224 |

All trials succeeded; any failed check aborts the benchmark with a nonzero exit, rather than silently dropping a sample. Each flood retained only the latest observation (revision 10,001), one logical plan while the worker was blocked, zero pending approvals/verifications, and produced zero effects after Stop. Do not extrapolate this evidence to a Mac, audio, model, rendering, or real application performance.

## P01 diagnostic timing

**Diagnostics** reports p95 from the Ask callback to the first view-bound `CADisplayLink` callback after the panel has been laid out and ordered front. It is a software timing proxy, not proof that the panel reached the display or that physical input was captured at the source. For 750 ms after Ask, it also samples frame intervals against the previous link callback's advertised next timestamp, rather than assuming a 60 Hz refresh rate. Gaps are estimated from skipped callback intervals; they are not dropped-composited-frame measurements. Both sample histories retain the latest 120 values, with no per-frame persistence or idle sampling.

No native timing values were collected in P01's Linux environment or on CI. Use the [real-Mac checklist](p01-mac-verification.md) to measure warm shortcut response, frame misses, and Stop during a held worker.
