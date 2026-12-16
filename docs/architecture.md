# Architecture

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

## P01 — Native companion

`apps/piplo-desktop` enters `piplo-macos` on the main thread. The AppKit controller owns the reducer, panel, status item, fixture sink, and input hooks. AppKit callbacks never wait on a planner. The foreground fixture matcher is an in-process, bounded title lookup; a single separate diagnostic worker holds at most one delayed job and one reply. The owner polls that slot only while the worker is outstanding. A new Ask can resolve a fixture command while the delayed lane is occupied. The 5-second resolution timeout is preserved; the 10-second reply exercises obsolete-generation rejection after cancel or timeout. The immutable fixture preview uses simulated time while awaiting human approval; it is not live desktop evidence.

The compact panel floats without activating Piplo. Only explicit Ask uses the panel as the key window. Stop cancels the reducer before changing the UI; it hides the panel and annotation and releases typing focus before rendering the non-key compact state. If Piplo became the active app, it requests restoration only for a still-running previous app, and never overrides a different app that has already taken focus. The click-through annotation and sample card use separate passive windows; the outline never marks unrelated real apps. The panel clamps to the invocation display's visible safe frame and re-evaluates that geometry on display changes.

Carbon registers discrete, exclusive shortcuts rather than intercepting keys; AppKit handles Escape in the panel. If remapping conflicts, the previous working registration remains available. Sleep, screen sleep and inactive user-session notifications cancel and hide the UI; a supplemental distributed screen-lock notification is best-effort and needs device validation. P01 has no privileged integration or permission lease to revoke. Quit removes the status item, unregisters shortcuts and observers, invalidates timers and signals worker shutdown; an outstanding worker is joined after the run loop returns.

Dependencies are pinned in `Cargo.lock`; only the macOS target builds the objc2 AppKit/Foundation/QuartzCore bindings. The Objective-C selectors and Carbon ABI are contained in the native modules with documented lifetime and threading assumptions. Native compilation and test jobs are distinct from actual device validation.

## P02 — Read-only perception and Guide

`piplo-perception` holds the platform-neutral window identity (process ID, launch lifetime, and window ID), session scope, monotonic observations, coordinate transforms, exact label/role matching, and a bounded BGRA crop. The native Guide session chooses the focused window of the frontmost non-Piplo app at invocation. It matches AX window bounds to exactly one on-screen, normal-layer window for that PID. Uncertain geometry clears the outline instead of transferring authority to a nearby window. Every accepted observation is revisioned; the old worker's slot is discarded on Stop or re-selection. A focused-app change, focused-window change, stale sample, or revoked AX trust cannot keep the old outline active. Ties are sorted top-to-bottom and a numbered choice previews that snapshot only, not a persistent selection across reorder.

AX reads happen on one worker, not on the render loop. AXObserver callbacks only set a dirty bit; unsupported notifications fall back to bounded refresh while Guide is open. A per-application IPC timeout, observation deadline, depth and node caps keep traversal finite; expiry and unreadable windows fail closed. The worker reads structure and metadata, not AX field values, and skips editable fields and their descendants. Available action names are metadata, not capabilities. Guide has no input-dispatch adapter: the only presentation effect is ordering Piplo's own click-through annotation.

Screen Recording is optional and requested only for explicit region inspection, never Ask or AX Guide. A short burst of three asynchronous samples uses a desktop-independent ScreenCaptureKit filter for the same PID/lifetime/window ID. The child-window exclusion selector must be present (macOS 14.2+); there is no display or application fallback. The requested pixel extent is bounded, the returned image must match it and the selected window geometry, and the crop maps validated top-left window points to actual pixel dimensions independently on each axis. Display outlines use a distinct AppKit Y-axis conversion. The crop is geometric evidence only: black/transparent pixels are reported as empty or possibly protected, not as a confirmed protection classification. Only bounded in-memory crop bytes and latest non-content diagnostics are retained during a burst. Cancel invalidates delivery immediately; an OS callback already in flight is not forcibly interrupted. Pixel data is never sent to the renderer, persisted, transmitted, or used to guess a label.

## P03 — Verified actions

`piplo-actions` defines an explicit semantic capability for the isolated native report fixture: set an enumerated filter, open a stable draft ID, and read app state without mutation. This is not a cross-app Drive or background implementation. No app other than the directly owned fixture has an action adapter. Guide remains a separate read-only path. No synthetic pointer, keyboard, or held-input path is installed, so there are no pressed inputs to release. The scripted diagnostic uses application-defined wakeup only to exit its own AppKit event loop.

`piplo-policy` owns one proposal, one one-shot approval and at most one in-flight receipt. A proposal is scoped to process lifetime, window, generation and observation revision; approval also binds its exact operation, expected state and expiry. Before submitting, the main-thread owner re-reads the capability state and checks those bindings, current focus, authority, enabled controls and unchanged user-edit epoch. The same owner handles Stop and takeover without queuing either behind observation. Once admitted, a receipt stays in flight until readback; Stop cannot undo that admission but forbids subsequent dispatch. Unrelated keyboard, mouse and scroll events in the fixture and loss of focus revoke the active journey. Sleep revokes authority too.

Verification checks actual filter/visible-row consistency and draft identity, not the adapter's acknowledgment. The filter must settle before selecting the latest draft from a fresh observation, ranked by fixture metadata and never row index. Ties stop the journey. The owner polls only while a receipt is in flight (50 ms, with an 800 ms verification deadline); a session has a 25 s budget and at most four admissions. Only an unchanged, idempotent filter operation may be proposed for one retry, with new approval; opening is never retried. Filter undo stores the previous filter and the exact expected later state. User edits and changes invalidate it, and undo needs separate approval. Logs include fixture receipts and timings, not typed commands or observed content.
