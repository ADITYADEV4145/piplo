# P06 cloud fixture verification

## Try the terminal fixture

```sh
cargo run --locked -p piplo-cli -- profiles
```

Start with `find December report`, then `approve`. The terminal stays Offline and shows a local verified highlight. Select `profile hybrid` and `jev on`, then enter `find the report for the final month`. Inspect the destination, labels, request and maximum estimated reservation. Enter `stop` or change profile before `send` to revoke the preview. Select `profile cloud` and `provider openai` to inspect the direct planner preview. No provider is contacted just by previewing. The terminal never captures images or audio.

Real calls are not part of CI. An authorized Mac smoke test would need a dedicated synthetic scope, an approved spend cap, and the appropriate generic password item in Keychain (service `org.piplo.inference`, account `jev` or `openai`). Do not add keys to command lines, fixture scripts or logs. Only enter `send` after reviewing those prerequisites and the outgoing preview; network authorization is separate from `approve`.

On Apple Silicon use `cargo run --release --locked -p piplo-desktop -- --voice-fixture`. The Offline indicator should say destination **none**. Type an exact report title and confirm it works without a preview. Select **Hybrid (Jev)** and type `find the report for the final month` to show the outgoing fields; switch to **Cloud (OpenAI)** or press **Stop** to revoke it. Resubmit in Cloud and confirm it previews a different destination. Without authorized credentials, do not use **Send preview**. Live use requires a second **Approve** after a typed provider proposal. Mac UI behavior has not been visually verified.

## Provider contracts checked 2026-12-16

| Path | Official references | Billing used by the fixture |
|---|---|---|
| Jev `typesafe/jev-1.14` | [API](https://thejevai.com/docs), [model](https://thejevai.com/typesafe-jev) | 630 credits per million input tokens; minimum one credit/request. Reconcile against `data.creditsUsed`. |
| OpenAI `gpt-5.4-2026-03-05` | [model](https://developers.openai.com/api/docs/models/gpt-5.4), [streaming](https://developers.openai.com/api/docs/guides/streaming-responses), [vision](https://developers.openai.com/api/docs/guides/images-vision) | Standard rates per million: $2.50 input, $0.25 cached input, $15 output. Image input is part of billed input tokens. Audio is unsupported. |
| OpenAI `gpt-6-luna` via `/v1/decisions` | [Decisions](https://developers.openai.com/api/docs/guides/decisions), [API reference](https://developers.openai.com/api/reference/resources/decisions/methods/create), [model](https://developers.openai.com/api/docs/models/gpt-6-luna) | Text-only fixture replay at $0.10 input, $0.01 cached input and $0.50 output per million tokens. Fixtures have no cache writes; live validation is pending. |

The durable ledger stores microcredits and nano-USD separately. An SQLite immediate transaction reserves the daily amount before sending; other processes and restarts see active reservations. Unused capacity returns on reconciliation. HTTP 401 releases the reservation at zero charge; timeouts and other failures with unknown usage retain the estimate. A process crash can leave a reservation counting against the remainder of its UTC day. A charge above reservation is recorded and blocks new calls but cannot undo a provider charge. This is not account-wide spend protection.

## Live terminal smoke test

On an Apple M4 Pro Mac running macOS 26.5, Cloud (OpenAI) produced `Verified Highlighted(CandidateId(1))` after approval and recorded 962,500 nano-USD in provider cost. Hybrid (Jev) ended around its 20-second deadline and counted 3,000,000 microcredits against the local cap as estimated usage, not a confirmed provider charge. A separate request to the same Jev endpoint with the same key returned HTTP 401 (`Invalid API key`) after about 1.7 seconds. The Mac CLI was not shown to have received that response. A loopback regression verifies that when Piplo receives a 401 it reports the provider and status without waiting for the body and releases the SQLite reservation. The original timeout and a successful Jev call remain unverified; old estimates are not retroactively changed.

## Fixture evidence

```sh
cargo run --release --locked -p piplo-cli -- cloud-eval
cargo run --release --locked -p piplo-cli --features local-model -- \
  cloud-eval --local-model MODEL_STORE_ROOT
```

Linux x86-64, Rust 1.95.0. The JSONL records per-stage timings, serialized bytes, fixture usage, and verified outcome for each case:

| Route | Label matches | Mock calls | Serialized bytes | Fixture spend |
|---|---:|---:|---:|---:|
| Deterministic-only | 3/4 | 0 | 0 | 0 |
| Offline (no weights) | 3/4 | 0 | 0 | 0 |
| Direct OpenAI replay | 4/4 | 3 | 2,261 | 1,200,000 nano-USD |
| Hybrid Jev replay | 4/4 | 3 | 1,127 | 3,000,000 microcredits |
| Luna Decisions replay | 4/4 | 3 | 1,340 | 45,000 nano-USD |
| Offline Qwen3-4B | 3/4 | 0 | 0 | 0 |

The local Qwen3-4B run loaded the pinned model in 13.16 s on Linux CPU. It abstained on the final-month paraphrase and correctly abstained on both unmatched cases. The three local model calls took 13.32 s, 8.78 s and 14.70 s respectively. This four-case comparison does not replace the held-out qualification and is not a Mac measurement.

The observed provider-path CPU stage summed 29,828 ns for OpenAI replay and 15,813 ns for Jev replay; neither is network latency or evidence of improved model quality. Jev remains optional.

Network namespace + `strace -f -qq -e trace=%network` recorded zero network syscalls for startup, exact command/readback, unresolved query and quit in the Offline terminal path. A loopback test verifies that cancelling an active, incomplete HTTP response makes the server observe socket EOF. Other contracts test completed vs. truncated SSE, malformed/unknown choices, deadline, HTTP status mapping, duplicate overlap, stale replies, text-only payloads and budget admission. Dependency wire tracing is disabled at compile time. The automated tests do not exercise live credentials or native Keychain access. Use hosted macOS CI, not Linux cross-compilation, for native compile/test/release evidence.
