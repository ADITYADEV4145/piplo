# Hands-free Call mode on macOS

Set up local Moonshine weights using the [voice setup](p04-mac-verification.md). Start the fixture from a logged-in Mac desktop session:

```sh
cargo run --release --locked -p piplo-desktop -- --call
```

Add `--idle-seconds 15` to test inactivity or `--local-model ROOT` for the [qualified offline model](p05-local-verification.md). Offline is the default. The microphone starts only after you select **Call → Start / End Call**, press **Command–Shift–K**, or use the matching window button. On first use, grant access and toggle again. The window shows **ON CALL · MIC ON** while capture is active.

1. With the window focused, say “Show me December.” Check that it displays and speaks the result. Say “Open December,” wait for the prompt, and say “Yes.” Check that opening happens only after consent.
2. Ask to open December again, then say “No, the November one.” Check for a new November proposal, not an opening of December. Say “No” and check that neither proposal dispatches. A later “Yes” on its own must do nothing.
3. With **Barge-in** shown, say “Open December,” then say “No, the November one” **while Piplo is still speaking**. Check that the December audio stops, your full correction is recognized, and only a fresh November proposal appears. Leave several replies uninterrupted and check that Piplo never recognizes its own voice. Repeat using the built-in speakers and microphone, then a headset. Record onset-to-silence timing on each route.
4. Try an indirect request with the optional local model loaded. Interrupt a pending resolution by saying “Show me November.” Check that the old reply never changes the fixture or gets announced after the new turn. Say “Stop” during a spoken reply and verify that synthesis and capture stop.
5. Only if intentionally testing a live route, choose Hybrid or Cloud before starting the call. An indirect request should show the destination, exact outgoing text and title fields, and the reservation estimate. Decline it first and check that no sending status appears. Then confirm a fresh preview and verify that any result needs a **separate** confirmation before action. Do not store session-only credentials.
6. If a device route cannot initialize voice processing, confirm that the indicator says **Barge-in unavailable; wait for replies**. Confirm that “Stop” still works during replies and that ordinary commands work after playback.
7. Check the microphone indicator after inactivity, Escape, losing window focus, and toggling the call off. It should return to **Microphone off** after teardown. Sleep or microphone errors also end capture.

Call mode controls the same synthetic report fixture as the voice demo, not arbitrary applications. On the voice-processing path, Piplo plays synthesized audio through the same AVAudioEngine as the microphone so Apple's echo canceller receives the playback reference. On the fallback path, approvals and ordinary commands remain gated during playback and briefly afterward; the independent lexical Stop detector stays live. Acoustic performance and timing need verification on a physical Mac.
