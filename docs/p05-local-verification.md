# P05 local prototype verification

The offline CLI can test exact report titles and approval without installing weights:

```sh
printf 'find November report\nstop\napprove\nopen December report\nchange\napprove\nopen December archive\napprove\nquit\n' |
  cargo run --locked -p piplo-cli -- offline
```

Only the last approval should verify an open. The fixture never interacts with the host desktop.

For two steps, enter `find December report then open November report` and approve twice. Step 2 is proposed only after step 1 is verified. Enter `change` between approvals to invalidate step 2 without opening the report.

## Install explicitly, then disconnect

```sh
export PIPLO_MODEL_ROOT="$HOME/piplo-models/qwen3-vl-2b"
cargo run --locked --release -p piplo-models --features installer --bin piplo-model -- info
cargo run --locked --release -p piplo-models --features installer --bin piplo-model -- install "$PIPLO_MODEL_ROOT"
cargo build --locked --release -p piplo-models --features vision --example vision_probe
```

Use `import ROOT DIRECTORY` instead of `install` to activate previously downloaded files. The installer also accepts `verify ROOT`, `repair ROOT` and `remove ROOT`. Allow 4,262,174,610 bytes for the initial install and 8,524,349,220 bytes for replacing an installed copy. The original weights are Apache-2.0 and are not included in the repository.

On Linux:

```sh
unshare --user --map-root-user --net /usr/bin/time -v \
  strace -f -qq -e trace=%network -o "$HOME/piplo-network.log" \
  target/release/examples/vision_probe "$PIPLO_MODEL_ROOT"
wc -l "$HOME/piplo-network.log"
```

The probe exits nonzero unless both requests return the expected ID. A zero-line trace is network evidence, not a substitute for the quality check.

On the Apple Silicon reference Mac, build with `MACOSX_DEPLOYMENT_TARGET=14.0`, then disconnect all outbound interfaces and run the already-built executable. Use `/usr/bin/time -l` for process memory and latency, and a privileged syscall instrument covering the process from exec to exit to check socket/connect/send calls, including DNS. Record OS, hardware and unified memory. Monitor Metal allocations separately; process RSS is not a unified-memory measurement. Physical Mac execution has not been done.

## What the probe exercises

The pinned snapshot specifies RGB input, mean and standard deviation 0.5 per channel, patch size 16, a temporal patch of 2 and spatial merge of 2. The probe uses an already sized 256×256 crop; it performs no resizing. The adapter normalizes RGB to [-1,1], repeats the single frame twice and packs channel/temporal/patch pixel vectors in 2×2 spatial merge order. Arbitrary shapes requiring resizing are not supported; exact parity with the reference image processor has not been established.

The Candle 0.11.1 Qwen implementation supplies no attention mask for multi-token prefill and its text rotary path takes sequential offsets rather than per-axis multimodal positions. These are implementation differences from the pinned model, not proof that either alone caused the failed decisions. The mistral.rs 0.8.1 probe could not resolve with existing Burn: its `serde-saphyr` requires `regex <1.13`, whereas Burn 0.22.1 requires `regex ^1.13.1`. Do not treat model-family support or successful compilation as validated model behavior.

### Raw VL output and constrained decisions

With the original `assistant\nRow:` prefix, the first greedy token was `151645`, decoded literally as `"<|im_end|>"` for both requests. The margins over the second token were 6.101 (text) and 3.010 (RGB). The old parser already trimmed whitespace; this was early termination, not extra whitespace around a digit. The pinned template calls for `<|im_start|>assistant\n`. In the pinned generation config both 151645 and 151643 are EOS, and 151643 is also BOS/pad. The crop uses the config's vision start/end markers 151652/151653 and image marker 151655. The probe observes only the first token; scoring does not generate a continuation or need an EOS loop.

After matching the template suffix, raw greedy output was `1900 "Request"` (text) and `151645 "<|im_end|>"` (RGB). Allowed-choice log probabilities in order `[abstain, November, December]` were `[-2.892, -0.267, -1.721]` and `[-1.941, -0.364, -1.824]`. Both selected **November**, the wrong answer. Load took 24,366 ms, first typed decision 26,542 ms (wrong), and RGB inference 5,210 ms. The earlier CPU prototype's measured peak RSS was 8,742,700 KiB. The experimental VL margin is provisional; vision remains disabled in the application.

### Metadata-only fallback

```sh
export PIPLO_META_ROOT="$HOME/piplo-models/qwen3-0.6b"
cargo run --locked --release -p piplo-models --features installer --bin piplo-model -- --metadata install "$PIPLO_META_ROOT"
cargo build --locked --release -p piplo-models --features vision --example metadata_eval
unshare --user --map-root-user --net /usr/bin/time -v \
  strace -f -qq -e trace=%network -e signal=none -o "$HOME/piplo-metadata-network.log" \
  target/release/examples/metadata_eval "$PIPLO_META_ROOT" held
```

The pinned Apache-2.0 Qwen3-0.6B revision is `c1899de289a04d12100db370d81485cdf75e47ca`. The installer verifies the original BF16 weights, config and exact local tokenizer (1,514,723,708 bytes total). This baseline uses the non-thinking template suffix with an answer prefix. The original probes encoded digits 0–8 as validated single-token aliases. Their log probabilities were conditional on the allowed choices. IDs never came from decoding model text. The larger-model and current vision probes use full titles instead.

On the five-case development split, the initial prompt abstained on every case, missing both expected targets. The revised prompt at a 1.0 margin abstained four times and selected a wrong row on a visual-only request. A 1.4 margin eliminated that wrong selection at the cost of recovering no positives (0 correct selections, 5 abstentions, 0 wrong). The threshold and prompt were frozen before running the six-case held-out split:

| Held-out case | Result |
|---|---|
| Unseen paraphrase | Abstained; expected December |
| Ambiguous labels | Abstained correctly |
| Missing item | Abstained correctly |
| Visual-only target | Abstained correctly |
| Misleading label | Correctly selected December |
| Changed metadata | Abstained; expected December |

Linux CPU: **1/3 expected selections, 5/6 abstentions (3 appropriate), 0 wrong selections**. Cold verification/load: 8,043 ms. First typed decision (abstention) took about 9,030 ms; first correct selection 14,321 ms. Per-case inference (including tracing) ranged 886–1,839 ms; process peak RSS was 3,924,544 KiB. The changed-metadata model case provides a single snapshot; actual stale-revision rejection is tested through the two-step CLI demo. The offline traces contained no network or DNS syscalls. No model-driven effects were executed. Metadata did not qualify and is not wired into the desktop or voice sessions; no physical Mac evidence was collected.

## Full-title qualification

Three examples in the prompt demonstrate a paraphrase, a missing item, and an ambiguous request. For each title and the explicit `None of these` option, the probe scores each continuation token conditioned on the prompt and preceding title tokens, using a full-vocabulary log-softmax, then averages over the title tokens. It does not score EOS. Matching labels tie and cannot select an arbitrary ID. The GGUF probe uses local paths only and is not an app backend or installer.

| Model | GGUF repository revision | Weights | SHA-256 |
|---|---|---|---|
| Qwen3-1.7B | `90862c4b9d2787eaed51d12237eafdfe7c5f6077` | `Qwen3-1.7B-Q8_0.gguf` (1,834,426,016 bytes) | `061b54daade076b5d3362dac252678d17da8c68f07560be70818cace6590cb1a` |
| Qwen3-4B | `bc640142c66e1fdd12af0bd68f40445458f3869b` | `Qwen3-4B-Q4_K_M.gguf` (2,497,280,256 bytes) | `7485fe6f11af29433bc51cab58009521f205840f5b4ae3a32fa7f92e8534fdf5` |

Qwen published both GGUF snapshots under Apache-2.0. The local tokenizer files came from the original model repos, revisions `70d244cc86ccca08cf5af4e1e306ecf908b1ad5e` (1.7B) and `1cfa9a7208912126459214e8b04321603b3df60c` (4B); both hash to `aeb13307a71acd8fe81861d94ad54ab689df773318809eed3cbe794b4492dae4`.

```sh
cargo build --locked --release -p piplo-models --features vision --example gguf_eval
fixtures=crates/piplo-models/examples
target/release/examples/gguf_eval "$WEIGHTS" "$TOKENIZER" "$fixtures/title-dev.tsv" calibrate
unshare --user --map-root-user --net /usr/bin/time -v \
  strace -f -qq -e trace=%network -e signal=none -o "$HOME/piplo-gguf-network.log" \
  target/release/examples/gguf_eval "$WEIGHTS" "$TOKENIZER" "$fixtures/title-held.tsv" "$FROZEN_MARGIN"
```

The 12-case dev and 36-case held-out files are separate. The held-out SHA-256 recorded before scoring was `cadaea1e86705aeb4a2ae70bef509d443b49e9f13a2daa14ff101cc51b77b255`. The dev calibration picks the smallest grid margin with the most correct selections and zero wrong selections. Both models selected 5 of 7 required targets correctly and abstained on all 5 no-match targets; the frozen margins were **2.0** (1.7B) and **3.0** (4B). The predeclared held-out gate requires at least 30 cases, zero wrong selections, and at least 80% recall on cases with an expected target.

| Held-out result (Linux CPU, two traced runs concurrently) | 1.7B Q8_0 | 4B Q4_K_M |
|---|---:|---:|
| Correct selections / required targets | 6/20 | 13/20 |
| Correct paraphrases / 16 | 6/16 | 13/16 |
| Abstentions (appropriate / missed required targets) | 25 (13 / 12) | 23 (16 / 7) |
| Wrong selections | 5 | 0 |
| Cold load | 32,459 ms | 33,310 ms |
| First typed decision | 42,333 ms | 43,821 ms |
| Warm latency p50 / p95 | 9,562 / 11,031 ms | 7,720 / 10,099 ms |
| Process peak RSS | 5,041,384 KiB | 9,431,576 KiB |

Both held-out runs exited 1 for quality, not a runtime error. No network or DNS syscalls were traced and no actions were dispatched. These timings include syscall tracing and CPU contention, and are not Mac performance estimates. Neither GGUF configuration is enabled or wired into desktop or voice. The 4B configuration was safer on this split but recovered only 65% of expected targets.

The full-title Qwen3-VL probe still failed. Mean log probabilities in order `[none, November, December]` were `[-0.240, -5.992, -7.225]` (metadata) and `[-0.326, -6.098, -7.549]` (RGB). Both requests abstained. Cold load was 24,158 ms, time to first typed decision 53,097 ms, RGB inference 40,663 ms, and peak RSS 9,172,176 KiB on Linux. Tracing recorded zero network syscalls. Vision stays disabled.

## Final 4B round and desktop opt-in

The same title scorer (no lexical prior) calibrated on 32 new development cases in `title-final-dev.tsv` (SHA-256 `b611e0b5be546e1b42aa385b568fe838ccfdeaa12501b7f6ac8e889b7d326685`), then evaluated the separate 38-case `title-final-held.tsv` once. The earlier held-out suite was not reused. The new held-out file was checked in before evaluation (SHA-256 `28aeb52b421436b3c0097bfe0f8a1e108a332c1249d88f197593a99e31b97679`). The frozen margin was **1.0**: dev selected 21/22 targets, correctly abstained on 10 no-match cases, and made zero wrong selections. The fresh holdout selected **24/25 targets**, including **22/22 paraphrases**, and made **zero wrong selections**. It abstained 14 times (13 appropriate, one missed target). That passed the existing 80% recall and zero-wrong qualification gate.

Use the same `gguf_eval` invocation above with `title-final-dev.tsv calibrate` for development, then `title-final-held.tsv 1` for held-out reproduction. Any rerun on this published suite is a reproduction, not another blind qualification.

Traced Linux CPU: 30,989 ms cold load, 39,874 ms to first typed decision, 6,022 ms warm p50, 8,884 ms warm p95, 9,443,664 KiB peak RSS. The network-denied trace contained zero network or DNS syscalls. These are Linux CPU measurements, not forecasts for a physical Mac.

```sh
export PIPLO_4B_ROOT="$HOME/piplo-models/qwen3-4b"
cargo run --locked --release -p piplo-models --features installer --bin piplo-model -- --metadata-4b install "$PIPLO_4B_ROOT"
cargo build --locked --release -p piplo-desktop
# Disconnect networking before launching the built executable.
target/release/piplo-desktop --voice-fixture --local-model "$PIPLO_4B_ROOT"
```

On a 16 GiB or larger Apple Silicon Mac, type or say “Find the report for the final month of the year” in the isolated voice/text fixture. For speech, first provide the local Moonshine weights as in [P04](p04-mac-verification.md). Check that a proposal cannot open or highlight anything until **Approve** is clicked. Exercise an exact command (no inference), an ambiguous request, Stop during loading, Stop after proposal, window focus loss, and an invalid model root. Confirm no late effects and that exact commands still work when weights are unavailable. Run the two-step fixture separately with `piplo-cli offline`. Use the disconnected syscall/memory procedure above to collect native evidence. No physical Mac or UI verification was run here.
