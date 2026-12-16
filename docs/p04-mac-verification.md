# P04 local voice verification

## Model setup

Obtain `config.json`, `tokenizer.json`, and `model.safetensors` from
[UsefulSensors/moonshine-tiny at revision 390624e](https://huggingface.co/UsefulSensors/moonshine-tiny/tree/390624ed33d594443aa4aa221f5b9f283b545b5a).
Keep them outside the checkout. Expected SHA-256 values:

| File | SHA-256 |
| --- | --- |
| `config.json` | `47a43777a14e17b1ffd5f533e021d4d18c3c475cbb96de0947ce409e16444ded` |
| `tokenizer.json` | `6579793438bc4fbafffacf699169ff53e3769c5a0a0f5e71cdee8853e8130deb` |
| `model.safetensors` | `867cd2215804859c55aa972d740bd5002be149b4e7526328c895d2408848c736` |

The English legacy Tiny weights are MIT. `speech-to-text 0.2.0` reads their
Safetensors checkpoint/tokenizer using Burn's Flex CPU backend. This adapter
re-decodes a bounded audio prefix for provisional text and decodes once more at
the endpoint. It does not preserve incremental model state. No runtime downloads,
provider, or daemon are used.

The [Moonshine Voice streaming models](https://moonshine-voice.readthedocs.io/en/latest/models/)
are distinct MIT ONNX artifacts, not interchangeable with the legacy checkpoint.
For English, `moonshine-rs 0.2.9` exposes the native incremental stream API.
Its ONNX Runtime path packages a static runtime on arm64 macOS and a shared one
on Linux; the wrapper is MIT/Apache-2.0. We inspected the API but did not run
an incremental model. We selected Flex to avoid requiring a native runtime
download during builds. This is not a quality comparison.

[Parakeet Realtime EOU 120M v1](https://huggingface.co/nvidia/parakeet_realtime_eou_120m-v1)
is English and uses an incremental end-of-utterance token. The original is
a `.nemo` checkpoint under the NVIDIA Open Model License. The
`parakeet-rs 0.5.0` candidate expects a converted ONNX encoder, decoder/joint
and tokenizer; its default runtime can use CPU. Those exported weights are
not bundled or interchangeable with Moonshine. See the [same-corpus CPU
comparison](../crates/piplo-speech/parakeet-comparison/README.md) for the
tested export, reproducible command, and results.

## Apple Silicon macOS 14+

```sh
export MACOSX_DEPLOYMENT_TARGET=14.0
cargo build --release --locked -p piplo-desktop
PIPLO_MOONSHINE_DIR=/absolute/path/to/moonshine-tiny target/release/piplo-desktop --voice-fixture
```

1. Launch without weights first. Type `open December` and press Return. The
   fixture should work without a microphone grant. Relaunch with the weights.
2. Hold **Hold to talk**. On first activation, deny the macOS microphone
   prompt; verify that the mic remains off and typing still works. Grant
   microphone access and activate again. The indicator and waveform should
   appear only during capture and turn off after release.
3. Enable **Hold planner**, then choose **Session mic**. Say “Open the
   December report,” then “Wait, the November one” before the held command
   dispatches. Only November should open if the interruption wins. Repeat
   after December opens; look for both the previous and new report in the UI.
   Say “wait, the other one” to exercise clarification.
4. While a plan is held, say “stop,” then try Escape and typing in separate
   trials. No canceled planner result should apply. “Dictate the word stop”
   must not act as a committed Stop.
5. Verify **End mic**, twelve seconds of silence, device unplug/hot-swap,
   Bluetooth rate changes, sleep, focus loss, and quit. The capture must
   stop without silently moving to another device. The app does not save audio.
6. Repeat at least 20 corrections before/after dispatch and log recognized
   commands, wrong targets and misses. For the warm timing gate, turn off
   **Hold planner**, keep session listening active so automatic endpointing
   applies, and sample known commands from the last voiced frame. The
   terminal reports nanosecond voice-dispatch and recognized-Stop timings.
   `voice_lexical_cancel_recognition_ns` identifies the independent detector;
   `voice_cancel_recognition_ns` identifies the general recognizer.
   Report p95 including endpointing; do not treat the clip replay as device
   latency. Repeat with the diagnostic enabled to test planner contention.
