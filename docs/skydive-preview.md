# Skydive-style voice preview on macOS

This is a voice-only, opt-in OpenAI Realtime desktop mode. Opening Skydive starts a call and connects to OpenAI while the microphone initializes. It also shares the display under your pointer if Screen Recording permission was already granted. The panel shows when sharing is on. Use **Stop screen sharing** to stay on the call without sending more frames. Don't dictate secrets or show private content; removing a frame from conversation context does not retract a transmission.

```sh
git pull --ff-only
cargo build --release --locked -p piplo-desktop
./target/release/piplo-desktop --skydive
```

Alternatively, choose **Skydive voice preview…** from Piplo's menu bar, or press **Control–Shift–V** if macOS let Piplo register the shortcut. Use **Start call** to call again after stopping. The preview uses an existing OpenAI API credential at Keychain service `org.piplo.inference`, account `openai`. It does not create or change the Keychain entry, and it does not require Moonshine. If the microphone prompt appears, grant access to continue. If access was denied, check **System Settings → Privacy & Security → Microphone** for Piplo or the launching terminal.

### Keep Keychain approval across development builds

An ad-hoc signature (`codesign -s -`) alone does not give rebuilt binaries a stable Keychain identity. Use a dedicated code-signing identity that you control (an existing Apple signing identity, or a local self-signed **Code Signing** certificate created with Keychain Access → Certificate Assistant). After each build, sign the exact executable you run using the same identity and identifier:

```sh
security find-identity -v -p codesigning
codesign --force --sign "<identity SHA-1 from the list>" \
  --identifier org.piplo.desktop target/release/piplo-desktop
codesign --verify --strict target/release/piplo-desktop
codesign --display --requirements - target/release/piplo-desktop
```

Check that the displayed designated requirement is unchanged after rebuilding and re-signing. Choose **Always Allow** only for the signed Piplo binary on the existing `org.piplo.inference` OpenAI item. If the item has old permissions, review that item's **Access Control** in Keychain Access and remove obsolete Piplo entries only. Do not choose **Allow all applications** or change the Keychain partition list globally. If you change the signing certificate or identifier, expect a new prompt. Apple explains how [stable code requirements identify an app to Keychain](https://developer.apple.com/library/archive/technotes/tn2206/_index.html).

1. Say “Reply with just the word hello.” Look for the input waveform and the two transcripts, and listen for the reply.
2. Speak over a reply to interrupt it. Barge-in is on by default when the running macOS audio engine reports voice processing on both its input and its playback output, with processing not bypassed. If voice processing is unavailable, the panel shows **Barge-in unavailable** and pauses mic upload only during playback and its short tail. You can still interrupt silent work by speaking, and Stop works regardless of the audio route.
3. Press **Stop**, use **Escape** in the panel, or press the global **Control–Shift–Period** if registered. These stop capture and queued playback and close the WebSocket without waiting for OpenAI. Saying “stop” also ends capture once the server recognizes it; it is not an offline emergency control and cannot be relied on during gated playback.
4. Say “Open Safari.” It should open without an approval prompt, and the panel verifies whether Safari became frontmost. If the action needs Accessibility, allow Piplo or Terminal in **System Settings → Privacy & Security → Accessibility**, then retry. Focus a disposable editable document and try “Type hello.” Posted keyboard or pointer events are reported as unverified; posting an event alone does not prove that the app applied it.
5. If Screen Recording isn't granted, voice still works. **Share display** can be used to request the permission or re-enable sharing without restarting the call. Move the mouse to the display you want Piplo to use. Try “Point to Safari’s address bar,” then “Click the address bar.” The first shows an annotation; the second should show a moving Piplo marker with a click ring. Coordinate actions refuse stale frames. Skydive samples about once a second during speech or work and about every three seconds when idle. It sends only changed frames and requests a fresh sample on speech onset and after dispatch.
6. Talk for several turns. If the network drops, the panel should reconnect and accept a fresh utterance; the new session does not carry over your conversation or replay unfinished actions. The call ends after five minutes without detected speech.

## Spending and timing

Skydive defaults to a local daily limit of **$5 USD**. Set `PIPLO_REALTIME_DAILY_CAP_CENTS` before launch to override it (for example, `PIPLO_REALTIME_DAILY_CAP_CENTS=250` for $2.50). Realtime reserves a small amount for each response, settles completed responses against reported usage when available, and releases cancelled responses. Transcription is estimated separately. This is not a provider-side cap; an individual response may cost more than Piplo reserved. At the limit, Piplo stops sending audio and screenshots, announces the pause once, and leaves the call open until Stop or idle timeout. Switch to `--call` for offline voice.

Skydive uses `~/Library/Application Support/Piplo/realtime-spend.sqlite3`, separate from the old `spend.sqlite3`. Old charges and blocked state do not carry over. At startup, pending reservations from an interrupted Skydive process are converted to estimates, not deleted, because OpenAI may have billed for them. To reset just Skydive's local accounting, quit every running Piplo instance and run:

```sh
mv "$HOME/Library/Application Support/Piplo/realtime-spend.sqlite3" \
   "$HOME/Library/Application Support/Piplo/realtime-spend.sqlite3.backup-$(date +%s)"
```

This does not refund provider charges. To diagnose latency, look for `Skydive: speech end -> response.create`, `response.create -> first audio`, and `tool dispatch -> done` on stderr. The first reports local setup and pending WebSocket writes separately. The second ends before buffering for playback. Screen capture can run during a turn, but new realtime image writes are deferred while speech or a reply is active.

To exercise the real WebSocket without a microphone, speakers, or screen sharing, stop any running Skydive call and run:

```sh
./target/release/piplo-desktop --skydive-selftest
```

The diagnostic uses the OpenAI Keychain credential and sends fixed, synthesized prompts over one socket. It checks three normal replies, interrupts a fourth after its first audio delta, then checks the replacement reply. It prints event timings, performs no desktop actions, and uses the local spend cap. It cannot test your input device, app targeting, or audio playback. If a live call reconnects, include the surrounding WebSocket close code, server error, and microphone restart lines when reporting the issue; redact private content before sharing logs.

To exercise actual desktop input without starting a voice call, open a blank TextEdit document, keep it focused, and run this from a second display or arrange for TextEdit to become frontmost before the first capture:

```sh
./target/release/piplo-desktop --task-selftest "Type hello into the blank TextEdit document."
```

This diagnostic consumes the same local budget, sends screenshots to OpenAI, and can change the desktop. It logs each step's latency and the outcome without printing the instruction or typed text. It stops without sending any action that needs approval; use **Control–C** to cancel it. A successful exit means the task model reported completion, not that the result was independently verified.

For protocol debugging, set `PIPLO_DEBUG_CU=1` before launching. Piplo writes the request and terminal stream response to private `/tmp/piplo-cu/step-N.json` files, one per provider exchange, with images removed and no authorization header. Traces can still contain private instructions, typed text, and provider output. Review and redact them before sharing. Move or remove the previous trace directory before a new run; Piplo will not reuse an existing directory. Normal timing logs break out the one session Keychain read, capture/setup, budget, request encoding, and HTTP first body byte versus total time.

The panel shows the `gpt-4o-transcribe` transcript, with no fixed input language. Set `PIPLO_DEBUG_TRANSCRIPT=1` only while debugging recognition: it prints final transcripts to local stderr, including superseded turns. By default transcripts are not logged. Do not share logs with private speech. Piplo does not log the credential or raw audio. Use the offline `--call` mode for scoped desktop commands and `--mic-check 12` to diagnose the local recognizer. When comparing recognition, use direct speech or a second device, not the Mac's own speakers: voice processing is designed to remove acoustic echo.

## Public reference and the implementation gap

[OpenAI's announcement](https://openai.com/index/meet-skydive/), [feature guide](https://learn.chatgpt.com/docs/features/skydive) and [Mac help](https://help.openai.com/en/articles/20001745-using-skydive-on-your-mac) describe a continuously aware assistant, direct manipulation with its own cursor, visual pointing, user override, and review before sensitive effects. The [Realtime WebSocket](https://developers.openai.com/api/docs/guides/realtime-websocket) uses `gpt-realtime-2.1`, server VAD, and 24 kHz mono PCM. The distinct [Responses computer-use guide](https://developers.openai.com/api/docs/guides/tools-computer-use) documents a screenshot/action/readback loop; it does not expose the ChatGPT app's internal Skydive implementation.

[Freefall](https://github.com/walidboulanouar/freefall/tree/2c67a77efcbe2b9241bc88e3819b78595f016530) was reviewed as an MIT-licensed reference. This compares the code paths, not measured latency. No Freefall source or assets are included in Piplo.

| Area | Freefall's OpenAI live path | Piplo's approach |
| --- | --- | --- |
| Voice turns | One Realtime socket, 24 kHz PCM, 300 ms server VAD, automatic responses and server interruption. Mini transcription by default; audible output is optional. | Same VAD duration and streaming format. Full GPT-4o transcription; client requests replies at audio commit for budgeting and exact approval. Live tools still wait for the final transcript. |
| Playback | Schedules audio chunks directly onto a separate AVAudioEngine player; no explicit first-packet jitter buffer in that path. Flushes queued audio on interruption. | First-packet buffer of about 40 ms, then stream deltas to the voice-processing audio graph. On speech onset, cut local playback, cancel generation and truncate unheard audio. |
| Screen | Change detection, up to 0.5 FPS for OpenAI while active, about one frame per three seconds idle; can send crops and retain two image items. | Adopted activity-based pacing while keeping full-frame coordinate mapping and a single current image. Fresh captures still bypass cadence after an action and on speech onset. |
| Tools | Separate `find`, `check`, `act`, `task`, `say` and `draw` operations; starts cancellable work on complete calls and remembers call IDs to avoid duplicate effects. | Realtime delegates desktop work through `do_task` and retains read-only pointing separately. The task driver rechecks input locally, does not replay on reconnect, and waits for final speech. |
| UI | Activity drives distinct listening, thinking, working, waiting, error and other states in its overlay. | Added call phases beside the waveform without replacing approval, connection and screen-sharing labels. |

The model can request app launch, HTTPS navigation, click, double-click, right-click, drag within one app, scroll, movement of Piplo's own marker, read-only pointing, focused Unicode typing, and an allowlist of navigation/editing keys. Single clicks and text insertion try Accessibility first. Synthetic input goes only to the validated app process, not the global pointer; a rejected or ambiguous Accessibility operation is not repeated as synthetic input. The independent, click-through marker glides between targets and shows click and typing cues. Ordinary requests can run without confirmation. Piplo checks the recognized request and Accessibility target for indicators of sending, purchasing, deletion, or credential fields. Ambiguous clicks and keys that may submit or delete also require a separate **Yes**; unknown Accessibility targets are refused. This is a conservative heuristic, not a guarantee that every app exposes accurate labels or intent. Keyboard automation is blocked in known terminals and script editors.

Desktop tasks use the Responses API's `gpt-6.2-sol` computer tool for up to 30 actions and 30 requests plus a final check. The first request provides a fresh JPEG as the current screen in a matched screenshot call and tool result, avoiding a separate bootstrap request. Images show the display under the pointer, capped at 1600 pixels on the longest side, with exact pixel dimensions and automatic detail. Set `PIPLO_CU_IMAGE_DETAIL=original` for a detail or latency comparison. Requests chain the previous response ID, which stores those responses on OpenAI's side and carries reasoning state forward. A screenshot-only request gets a fresh screenshot without counting as an action or being narrated, but still consumes a provider request. Piplo accepts ordered action batches, refreshes the local frame and checks the display and target before continuing a batch, and stops on provider safety checks rather than acknowledging them automatically. Command+T, Command+L and Command+Space are allowlisted but routed only to the verified app, not the global keyboard. A sensitive local step pauses for a separate spoken **Yes**. Stop, new speech and ending screen sharing cancel running tasks. Give a new instruction to redirect; it starts from the current screen, not by replaying the old task. Piplo can narrate progress while checking the result; it does not announce unverified completion.

Realtime can start preparing a reply as soon as the server commits the audio at speech end, without waiting for the separate transcription. Desktop effects still wait for the final transcript and local policy check; Piplo does not act on unfinished speech.

Standalone “Open Safari” and “Open example.com” requests use the local app and HTTPS dispatch path as soon as the transcript is final, without waiting for a model tool call. “Type hello into the blank TextEdit document” can also run locally: Piplo checks that the focused TextEdit document is blank, inserts through Accessibility, and reads back the result before reporting success. That route needs no cloud verification request. The headless task self-test still exercises the general model loop. Desktop tasks additionally report `Skydive: task step … ms` and `Skydive: task outcome …`.
