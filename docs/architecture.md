# Architecture — P00

Piplo lives in one process. P00 uses only a synthetic desktop and a deterministic report matcher; it does not interact with macOS or call a model.

| Component | Responsibility |
| --- | --- |
| `piplo-core` | Platform-free IDs, observations, intent scope, proposals, receipts, outcomes and transition rules |
| `piplo-runtime` | Single-owner reducer, injected monotonic clock, generation invalidation and dispatch policy |
| `piplo-fixtures` | Fake desktop, independent highlight readback, virtual-time JSONL replay and stress harness |
| `piplo-cli` | Terminal preview, local approval, stop, and replay/benchmark entry points |

```mermaid
flowchart LR
    Control["Reliable control: begin, submit, approve, Stop"] --> Runtime["Single-owner session reducer"]
    Observe["Replaceable observations"] --> Latest["Latest snapshot (one slot)"]
    Latest --> Runtime
    Runtime -->|"Owned snapshot + typed intent"| Worker["Planner (bounded worker)"]
    Worker -->|"Revision- and generation-bound proposal"| Runtime
    Runtime -->|"Fresh, scoped, approved highlight"| Desktop["Synthetic desktop sink"]
    Desktop -->|"Independent state readback"| Runtime
    Runtime --> UI["Preview, receipt, verified result"]
```

## State machine

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Listening: begin
    Listening --> Resolving: submit scoped intent
    Resolving --> Resolving: obsolete revision; poll latest
    Resolving --> Paused: multiple exact matches
    Paused --> Resolving: choose a current candidate
    Resolving --> AwaitingApproval: unique candidate
    AwaitingApproval --> Acting: local policy admits approved action
    Acting --> Verifying: sink accepts; receipt recorded
    Verifying --> Idle: independent verification succeeds
    Canceled --> Listening: begin
    Failed --> Listening: begin
```

Any active state (`Listening`, `Resolving`, `Paused`, `AwaitingApproval`, `Acting`, `Verifying`) may transition to `Canceled` or `Failed`. `Acting` is a synchronous admission step, not a wait. Stop is a no-op when no turn is active; the caller can still clear its presentation. Only successful verification returns an active turn to `Idle`.

## Invariants

- **Control bypasses perception and planning.** The owner calls control methods directly; no control is queued behind observations or a worker receive. Observation replacement, cancellation and dispatch admission are serialized by this owner. Stop invalidates the generation and drops unresolved policies, approvals and verification waits before it returns. It cannot rewind a dispatch admitted before Stop.
- **Memory is bounded.** The reducer retains one latest observation, one logical plan, one set of candidates and at most one verification. Observations contain at most 64 reports with titles of at most 128 bytes. The synthetic planner driver holds at most one additional owned snapshot outside the reducer. Future adapters must only take new jobs when a bounded worker is available; cancel does not reclaim a snapshot already owned by a worker.
- **Proposals are not permissions.** A worker gets typed intent and a snapshot, never a sink. Reply keys include session/turn/generation and observation revision. Stale and duplicate replies are ignored. Identical report titles retain distinct IDs and require clarification; the reducer also checks the proposed candidates against the complete scoped set.
- **Admission checks run at dispatch.** The reducer checks the exact local approval token, scope, current generation, and revision against a snapshot no older than 1,000 ms. Moving a window changes its revision and invalidates an earlier approval. The synthetic sink checks its own snapshot again. It is nonblocking; any future native adapter must preserve stop/admission ordering and revalidate across an asynchronous boundary.
- **Evidence is separate.** A preview renders the proposed bounds and makes no changes. Sink acceptance produces an `EffectReceipt`. Only a matching readback under the same active receipt can produce a verified `Outcome`. Timeout, cancel and mismatch are not success; a receipt already recorded is retained until the next turn.
- **Time and diagnostics are explicit.** Resolution/clarification/approval time out after 5,000 ms; verification after dispatch times out after 1,000 ms. The owner may call `tick` to expire passive work. Replay drives virtual monotonic time and streams reason codes, observation age, queue depth and cancel time. The fake terminal demo advances virtual time with commands rather than timing the user's typing. No raw desktop, clipboard or microphone data is obtained or persisted.

P01 should keep this ownership model in the native UI and use one bounded planner adapter, with a reliable local Stop path. It must not synchronously wait for the planner on the UI thread.
