# P02 real-Mac verification

**Status:** Pending physical Apple Silicon testing. Hosted CI compiles, links and runs tests; it does not open these windows or grant privacy permissions. Use only the synthetic fixture and a blank test workspace.

```sh
uname -m
sw_vers
rustc -vV
export MACOSX_DEPLOYMENT_TARGET=14.0
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo build --workspace --release --locked
target/release/piplo-desktop &
target/release/piplo-desktop --guide-fixture
```

1. Focus **Piplo Guide Fixture · Synthetic Reports** and choose **Piplo → Guide focused window…**. If prompted, grant Accessibility in System Settings, relaunch if required, then focus the fixture and choose Guide again. No Screen Recording access is needed for this step.
2. Enter `Show me the December report`. Expect one click-through outline around the December row, not the November or Annual row and never the secure field. **Reorder** should move the outline. **Rename** should remove it until the original label returns. **Duplicate** should remove the unique outline and offer numbered top-to-bottom choices; enter `choose 2` to preview one in the current snapshot.
3. Open **Dialog** while a target is highlighted. The old outline should clear; the identical title in the modal window must not be highlighted by the previous session. Focus the original window and invoke Guide again. Repeat with two separate fixture processes at different locations, changing focus and moving windows across monitors with different scales and negative origins.
4. While the outline is visible, click a fixture control beneath the overlay and confirm it is not intercepted. After entering the query, do not touch the fixture; check that focus, caret, secure field and report contents do not change on their own. Press Escape/Stop while updates are outstanding and confirm no outline returns on its own. Revoke Accessibility and repeat with sleep/lock; the outline must disappear.
5. On macOS 14.2+, with a unique outline, select **Diagnostics → Inspect outlined region (Screen Recording)**. Deny permission first: AX-only Guide must remain usable. Grant it and retry. Expect changed/unchanged counts and peak crop bytes, not a screenshot or labels. Cover the fixture with another window while it remains selected, then try an offscreen or unavailable window. Verify that no unrelated window is sampled; failures must not fall back to display capture.
6. Start capture and immediately switch to another fixture window before callbacks finish. Confirm late results do not appear in the new session, and retry on the newly selected target. Only run this test against synthetic fixtures. Repeat by stopping or moving the selected window mid-burst.

## Measurement

Record device, OS/build, display scale/refresh and power mode. After 10 warm-up trials, collect at least 30 trials and record missing/wrong outlines separately. Use a high-frame-rate recording of the local fixture to measure visible fixture-change-to-correct-outline p50/p95; do not report that as a ScreenCaptureKit metric. Separately instrument the native capture callback boundary and first applicable AppKit presentation if measuring capture-to-visible-outline; this phase does not use pixels to select the outline, so do not present the standalone burst as an OCR-to-outline path.

Measure per-process CPU with Activity Monitor or `top -l 30 -s 1 -pid <piplo-pid> -stats pid,cpu,mem` under both no active Guide and Guide on an unchanged window. Read **Diagnostics** for element count, age and peak retained crop bytes. Peak crop bytes exclude framework-owned frame storage; report them separately from process memory. Record the fixture scenario, trial count, measured values, and any unavailable results in [status](status.md). Do not share raw images or unrelated desktop content.
