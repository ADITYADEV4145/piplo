# Hands-free Call mode on macOS

From a logged-in Mac desktop session:

```sh
cargo build --release --locked -p piplo-desktop
./target/release/piplo-desktop --mic-check 15
./target/release/piplo-desktop --call
```

Call and `--mic-check` prefer Apple's on-device recognition, with no Piplo model download. Allow **Speech Recognition** on first dictation. The default language is the Mac's configured language; set `PIPLO_DICTATION_LOCALE=hi-IN` (or another supported locale) to switch, without translation. Availability depends on the device and language assets installed by macOS. The [optional Moonshine Tiny model](p04-mac-verification.md) is a fallback when `PIPLO_MOONSHINE_DIR` is set, or can be forced with `PIPLO_DICTATION=moonshine`. No Whisper weights are bundled or required.

Speak into the microphone during `--mic-check`. It reports the capture backend, RMS and sample counts, VAD onsets and endpoints, and final transcripts. Use your voice or another device as the speech source: the voice processor may suppress audio played through the Mac's own speakers. If there is no sample count, check the selected Sound input and the **Privacy & Security → Microphone** grant for Piplo or the terminal that launched it. The Call window shows input level and the most recent transcript; terminal stderr includes recognized text and intent. Do not share a diagnostic transcript that contains private speech.

Add `--idle-seconds 15` to test inactivity or `--local-model ROOT` for the [qualified offline report model](p05-local-verification.md). Offline is the default. Start with **Call → Start / End Call**, **Command–Shift–K** in Piplo, the window button, or the **Piplo Call** menu-bar item. On first use, allow the microphone prompt and toggle again. The menu-bar item stays visible when another app is in front; use it or spoken Stop to end an active call.

1. With the window focused, say “Show me December.” Check that it displays and speaks the result. Say “Open December,” wait for the prompt, and say “Yes.” Check that opening happens only after consent.
2. Ask to open December again, then say “No, the November one.” Check for a new November proposal, not an opening of December. Say “No” and check that neither proposal dispatches. A later “Yes” on its own must do nothing.
3. With **Barge-in** shown, say “Open December,” then say “No, the November one” **while Piplo is still speaking**. Check that the December audio stops, your full correction is recognized, and only a fresh November proposal appears. Leave several replies uninterrupted and check that Piplo never recognizes its own voice. Repeat using the built-in speakers and microphone, then a headset. Record onset-to-silence timing on each route.
4. Try an indirect request with the optional local model loaded. Interrupt a pending resolution by saying “Show me November.” Check that the old reply never changes the fixture or gets announced after the new turn. Say “Stop” during a spoken reply and verify that synthesis and capture stop.
5. Only if intentionally testing a live route, choose Hybrid or Cloud before starting the call. An indirect request should show the destination, exact outgoing text and title fields, and the reservation estimate. Decline it first and check that no sending status appears. Then confirm a fresh preview and verify that any result needs a **separate** confirmation before action. Do not store session-only credentials.
6. If a device route cannot initialize voice processing, confirm that the indicator says **Barge-in unavailable; wait for replies**. Confirm that “Stop” still works during replies and that ordinary commands work after playback.
7. Say “Open Safari,” then “Yes” after the preview. Check that Safari becomes the foreground app before Piplo says “Opened Safari.” Switch to another app, say “Switch to Safari,” and approve. Say “Quit Safari,” decline, then repeat and approve. A save prompt or timeout is not a verified quit.
8. Try “Open example dot org,” “Search for Apple Silicon,” and “Show Downloads in Finder.” Each previews the exact request before sending it. Browser/Finder verification uses the focused window's AX document where the app exposes it. A browser redirect or missing AX access can leave a request unverified.
9. Focus a plain TextEdit document and say “Type Hello from Piplo,” then “Yes.” Verify the insert; repeat but move the caret during the proposal and confirm that the changed selection blocks insertion. “What app is this?” reads the foreground app; “What's on my screen?” also reads its AX window title if available. Enable **Accessibility** for Piplo or the launching terminal for AX reads and TextEdit. Piplo does not type into other apps.
10. Check the microphone indicator after inactivity, Escape in Piplo, Stop from the menu bar, and toggling the call off. It should return to **Microphone off** after teardown. Changing foreground apps does not end an active Call; sleep or microphone errors do.

Desktop intents use an explicit local allowlist, not model-generated actions. The optional model still helps with report selection only. On the voice-processing path, Piplo plays synthesized audio through the same AVAudioEngine as the microphone so Apple's echo canceller receives the playback reference. On the fallback path, approvals and ordinary commands remain gated during playback and briefly afterward; the independent lexical Stop detector stays live. Acoustic performance and timing need verification on a physical Mac.
