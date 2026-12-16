# Parakeet CPU comparison

This is a standalone Rust measurement tool, not a desktop dependency. Use
the [Parakeet Realtime EOU 120M v1 ONNX export at 6dc2932](https://huggingface.co/altunenes/parakeet-rs/tree/6dc29320cd91b7f89552bd27cf2042faebc65f70/realtime_eou_120m-v1-onnx)
and [ONNX Runtime 1.28.0 CPU](https://github.com/microsoft/onnxruntime/releases/tag/v1.28.0).
Original English weights: [NVIDIA Open Model License](https://huggingface.co/nvidia/parakeet_realtime_eou_120m-v1).
No runtime or weights are distributed by Piplo.

```sh
cargo run --release --locked \
  --manifest-path crates/piplo-speech/parakeet-comparison/Cargo.toml -- \
  /path/to/realtime_eou_120m-v1-onnx /path/to/libonnxruntime.so
```

The tool feeds the same seven WAVs as the Moonshine replay. It supplies 1 s of
zero-valued initial history for the wrapper and adds at least 500 ms of trailing
silence; audio clocks exclude the initial history. The stream is reset between
clips. Scoring uses text up to the first EOU marker or the end of replay if no
marker arrives. Results without EOU are **not** claims of live dispatch.

| Clip | CPU transcript | First text (audio ms) | EOU (audio ms) |
| --- | --- | ---: | ---: |
| december | open the december report | 760 | — |
| correction | why i don't know if i'm running | 1240 | 2840 |
| correction-clear | wait the november one | 920 | 2200 |
| stop | stop | 760 | 920 |
| dictation | dictate the word stop | 920 | — |
| noisy | find the no event very hard | 1080 | 2680 |
| pause | the december third | 1880 | — |

Linux x86-64 / Xeon: cold load **877 ms**; WER **16/26** using the same
non-alphanumeric split as the Moonshine replay; parser intent **4/7**;
wrong target **0/5**, false stop **0/6**, missed stop **0/1** on scored text.
Warm CPU decode wall time was 140–551 ms per clip (excluding audio arrival).
This small synthetic test does not establish model quality on human speech
or Mac latency. Piplo keeps Moonshine as the integrated recognizer.
