# P03 real-Mac verification

**Status:** Pending device execution. GitHub's Apple Silicon runner compiles, links and runs noninteractive tests; it does not open the fixture or exercise WindowServer behavior.

```sh
uname -m
sw_vers
rustc -vV
export MACOSX_DEPLOYMENT_TARGET=14.0
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo build --workspace --release --locked
target/release/piplo-desktop --action-fixture
```

1. Focus the synthetic fixture and select **Reorder**. Type `Filter reports to December and open the latest draft` and press Return. Approve the filter. The November row should disappear and the remaining rows should reorder. Approve the second step. Look for **Verified document #12** and independently check the open document in the fixture.
2. Choose **Undo filter**, then approve. Verify that all rows are visible again and the document is still open. Repeat the journey, manually edit the fixture with **Reorder**, then check that Undo is unavailable rather than overwriting the user's change.
3. Reset, turn on **Toggle tie**, then repeat the first approval. Expect ambiguity and no open step, even though the filter already ran. Try an unrelated request and confirm that the fixture rejects it without a receipt.
4. Stop with Escape or the Stop button before approval and midway through the same journey. No later approval should dispatch. Immediately after approval, Stop may report an in-flight receipt; the admitted effect may still appear, but must not start a new step. Switch focus to another app while approval is pending, then return. Confirm the old approval cannot run. Repeat with a click on an unrelated fixture control and with sleep.
5. In the default mode, try `Read fixture`, `Focus fixture`, `Insert fixture note`, `Select draft 12`, `Scroll reports down` and `Scroll reports up`. Confirm that text insertion is limited to the named synthetic note and that selection does not open a draft. Check that requests to send, pay, delete, change permissions or enter credentials produce no receipt or mutation.

## Compare the dispatch and readback paths

```sh
target/release/piplo-desktop --action-fixture --foreground-drive
target/release/piplo-desktop --action-fixture --background-ax
```

- In **Foreground Drive**, the draft approval should display a fixture-relative click location. Complete the journey once, then repeat and change focus or scroll before approving the draft. The pending click should stop, not open or select a different row. Verify that the system pointer does not move and that another app receives no click. The app's private down/up pair is not a global mouse event.
- **Background AX** requires Accessibility permission. Check that launch without permission fails rather than switching modes. With permission granted, approve the exact fixture journey and confirm that an admitted step can reconcile without taking focus back if you switch apps. Return to approve the next step. Repeat with permission revoked and check that no unapproved step runs and there is no foreground fallback.
- Check a verified receipt for `wake=Accessibility` with permission granted. Repeat in the semantic fixture with permission absent and expect `wake=Poll`. Both paths should prove the same state. Report if the AX notification or dispatch route cannot be exercised; a polling verification alone does not prove notification delivery.

## Run the seeded native journey

Use a foreground local desktop session without unrelated input. Run:

```sh
target/release/piplo-desktop --action-fixture --scripted
```

The script runs 30 pre-dispatch cancellations and 30 filter/reorder/open journeys against the same AppKit adapter, with seeded delays between steps and no synthetic user input. It stops on the first failed assertion with a nonzero exit. Record the reported `stop_to_inhibition_ns` p50/p95 separately from `dispatch_to_readback_ns` p50/p95. The former begins as the fixture owner handles Stop and ends when policy authority has been revoked; it does not include delivery of a physical event to the operating system. The latter includes polling cadence and ends at independent AppKit state, not at visible composition. For manual Stop, the fixture logs a separate callback-to-inhibition sample when Escape or the Stop button is delivered.

Record device, OS/build, trial counts, failures and timing boundaries in [status](status.md). Do not label a successful compile, synthetic fault test, or fast app acknowledgment as a native verified result.
