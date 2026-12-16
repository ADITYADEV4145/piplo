# P01 real-Mac verification

**Status:** Not run on a physical Mac. Hosted macOS CI compiles, links, and runs test code; it does not exercise any WindowServer interaction in this checklist.

## Setup and demo

Use an Apple Silicon Mac on macOS 14 or later with Rustup. From the repository root:

```sh
uname -m
sw_vers
rustc -vV
export MACOSX_DEPLOYMENT_TARGET=14.0
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo build --workspace --release --locked
cargo run -p piplo-desktop
```

Piplo should show a **Demo** pill and menu-bar item without an access prompt. In a blank local editor with no personal content, leave a sample line and place the caret in it. Invoke **Ask…** or **Control–Shift–Space**, type `Find the December report`, and press Return. Expect proposal #1 and a separate click-through outline over a synthetic card. **Verify** or **Command–Return** approves the mock effect and verifies its readback. Type another request to replace it, such as `Find the November report`. **Escape**, **Stop**, or **Control–Shift–Period** (when registered) cancels and clears the annotation. **Settings** shows the actual active shortcuts and any conflicts.

## Device checklist

- [ ] Launch without permissions; initial compact display and updates do not take focus from the editor. Only explicit Ask focuses the native field.
- [ ] Complete 100 open/close cycles. Use both the menu and shortcut; watch for orphan windows, lost focus, duplicate status items, or old results returning after Stop.
- [ ] Use keyboard only: Ask, type, Return, tab through visible controls (test with Full Keyboard Access), Command–Return to Verify, Escape to Stop. Confirm the same safety path with the button, menu item, and registered global Stop.
- [ ] Remap Ask to each preset, check the old combo stops invoking, quit/relaunch to check persistence. Use two local instances to test an occupied registration; an unsuccessful remap keeps the prior binding. Keep this test local, and quit both instances afterward.
- [ ] Confirm the editor's last caret regains keyboard focus after dismissal. Switch to a different app while Piplo is open and confirm dismissal does not bring the initial editor back over that app.
- [ ] Try a fullscreen Space and multiple monitors. Invoke on each display, move the pointer, change resolution, and unplug a secondary display while previewing. Confirm both panel and synthetic windows remain in view and the outline does not intercept clicks.
- [ ] Check light/dark while visible, Increase Contrast, Reduce Motion, larger text preferences, and VoiceOver. Confirm status text and shapes, Ask/edit/Verify/Stop accessibility, and readable or safely truncated text. With Reduce Motion on, transforms should not run.
- [ ] Use **Diagnostics → Run 10-second delayed planner**. At around five seconds the untouched request should time out, with no eventual preview. Retry and press Stop while the worker holds a reply. Immediately Ask for the November report, verify it, and leave that view up beyond ten seconds. Confirm the diagnostics item reports **Obsolete demo reply discarded** and no previous December result appears.
- [ ] Repeat with lock, sleep and fast user switching during the delay. Confirm cancellation, no surprise reopen on wake, and a fresh Ask working afterward. There are no privileged permissions to revoke in this phase.
- [ ] Quit while a delayed job is held; confirm the app exits, the menu item disappears and the Ask/Stop shortcuts no longer fire.

## Measurement and evidence

Record device, OS/build, refresh mode, power mode, display layout and conditions. Warm up with 10 open/close cycles; measure the next 100. Record shortcut-to-visible p50/p95 using a high-frame-rate recording that can correlate the physical key and first visible pill response; measure delivered frames against actual refresh, not a fixed 60 Hz assumption, and report missed frame percentage separately. Record idle and held-worker conditions separately. If collecting physical Stop timing, use a local fixture trace of when dispatch authority was revoked and correlate it with the physical event; disappearance of the panel alone is not dispatch inhibition.

The in-app frame callback p95 and callback gap ratio are supporting diagnostics, not substitutes for measured display response. Record any failures as failures rather than drop them from the report. Capture only synthetic panels and remove any personal desktop data before sharing screenshots. Add completed results and evidence to [status](status.md), including separate notes for anything still pending.
