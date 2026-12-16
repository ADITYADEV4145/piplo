# P07 workflow verification

## 60-second offline demo

From the repository root, run `sh docs/p07-demo.sh`. The first pass stops after showing the exact selected reports, output location, and diff. Approve must then do nothing. The second pass writes and reads back one verified draft; a second approval must do nothing. Undo then verifies removal. The terminal demo output directory is disposable; source links point to the bundled synthetic reports in the checkout used to build Piplo and remain valid while that checkout stays in place.

The table should have these exact cells:

| Metric | 2026-11-01 | 2026-12-01 |
| --- | --- | --- |
| latency | 135 ms | 0.12 s |
| accuracy | Missing | 98.7 % |

The original units are preserved, not silently converted or used to compute a difference. Duplicate dates, stale report values, symlinks, traversal, a locked directory, and output names already in use cause rejection or safe revision selection. Publication is a no-replace atomic link of the staged draft; success requires exact content readback. Older outputs are never removed.

## Experimental Teach

```sh
cargo run --locked -p piplo-cli -- teach STORE.sqlite3 review "monthly" SOURCE OUTPUT r-nov.txt r-dec.txt --focused --table
cargo run --locked -p piplo-cli -- teach STORE.sqlite3 save "monthly" SOURCE OUTPUT r-nov.txt r-dec.txt --focused --table
cargo run --locked -p piplo-cli -- teach STORE.sqlite3 edit "monthly" SOURCE OUTPUT r-nov.txt r-dec.txt --table
cargo run --locked -p piplo-cli -- teach STORE.sqlite3 dry-run "monthly" SOURCE OUTPUT r-nov.txt r-dec.txt
cargo run --locked -p piplo-cli -- teach STORE.sqlite3 replay "monthly" SOURCE OUTPUT r-nov.txt r-dec.txt
cargo run --locked -p piplo-cli -- teach STORE.sqlite3 delete "monthly"
```

Substitute disposable directories and bounded synthetic text reports using the same date/metric format as the demo. A named workflow stores semantic steps and their preconditions, expected results and stop rules. Files and directories are fresh parameters, never saved approvals. `dry-run` cannot write. `replay` shows the exact diff and destination and waits for `approve`. It rechecks the stored version, source selection and prior draft, then publishes and reads back one revision. Press Return to keep it, or enter `undo` to remove the new, unedited file. This is not a global keyboard or screen recorder.

## Physical macOS checklist

1. Create an empty disposable output directory and open a disposable TextEdit document. Run `cargo run --release --locked -p piplo-desktop -- --report-demo OUTPUT_DIRECTORY` from Terminal. Enter the comparison request and then `drive` to explicitly open the isolated native fixture.
2. **Guide and Drive:** Enter `Filter reports to December and open the latest draft`. Click **Guide: Approve**. Verify that the read-only outline points to **Approve step** and does not itself change the filter. Approve the filter and the Drive click separately. Confirm document #12 in the fixture and select **Continue / close**. Return to Terminal for the metric and table corrections and exact diff. If Drive was stopped or did not verify, there is no background write.
3. **Background:** Approve the reviewed draft, switch to TextEdit within five seconds, and keep typing. Verify the caret, window and frontmost PID are unchanged across publication. The menu-bar item shows waiting, writing, verification, or a recovery message. The app compares TextEdit PID at dispatch and when it receives the verified receipt; this is not full caret or transient-focus evidence.
4. On a verified receipt, choose **Undo unedited draft** to verify removal, or explicitly **Reveal in Finder** (changes focus). In another trial edit the new draft first and confirm Undo refuses to remove it. Undo is available while the receipt stays open, checks identity, modification metadata and exact content, and serializes with other Piplo writes; do not race it with another process changing the same path. Test **Stop** from the menu or **Control–Shift–Period** if registered. Confirm a prepublication Stop produces no draft. Close the status item and delete disposable data when finished.

For real Finder Guide on a disposable window or to test renamed controls, follow the [Guide checklist](p02-mac-verification.md). Hosted macOS CI is compile/test/link evidence only. Physical Finder/TextEdit, caret preservation, visual verification and recording remain pending. The hero workflow uses scoped local file I/O; no live Hybrid/provider evaluation was possible without credentials.
