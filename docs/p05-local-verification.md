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

The pinned Apache-2.0 Qwen3-0.6B revision is `c1899de289a04d12100db370d81485cdf75e47ca`. The installer verifies the original BF16 weights, config and exact local tokenizer (1,514,723,708 bytes total). The adapter uses the pinned non-thinking template suffix with an answer prefix. Both adapters encode digits 0–8 as one-token aliases, checking each against the installed tokenizer rather than assuming the numeric candidate ID itself is one token. Log probabilities are conditional on the allowed choices; the top-two gap is also the full-vocabulary log-probability gap. IDs never come from decoding model text.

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
