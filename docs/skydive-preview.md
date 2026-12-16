# Skydive-style voice preview on macOS

This is a voice-only, opt-in OpenAI Realtime desktop mode. Opening the panel does not turn on the microphone or contact OpenAI. **Start mic** streams microphone audio and, if macOS allows Screen Recording, shares the display under your pointer. The panel shows when sharing is on. Use **Stop screen sharing** to keep using voice without sending more frames. Don't dictate secrets or show private content; removing a frame from conversation context does not retract a transmission.

```sh
git pull --ff-only
cargo build --release --locked -p piplo-desktop
./target/release/piplo-desktop --skydive
```

Alternatively, open **Skydive voice preview…** in Piplo's menu bar, or press **Control–Shift–V** if macOS let Piplo register the shortcut. The preview uses an existing OpenAI API credential at Keychain service `org.piplo.inference`, account `openai`. It does not create or change the Keychain entry, and it does not require Moonshine. If the microphone prompt appears, grant access and press **Start mic** again. If access was denied, check **System Settings → Privacy & Security → Microphone** for Piplo or the launching terminal.

1. Say “Reply with just the word hello.” Look for the input waveform and the two transcripts, and listen for the reply.
2. In voice-processing mode, speak over a reply. Playback should cut when the server reports speech onset. If voice processing fails, the panel says barge-in is unavailable and gates outgoing microphone audio during replies to avoid a feedback loop.
3. Press **Stop**, use **Escape** in the panel, or press the global **Control–Shift–Period** if registered. These stop capture and queued playback and close the WebSocket without waiting for OpenAI. Saying “stop” also ends capture once the server recognizes it; it is not an offline emergency control and cannot be relied on during gated playback.
4. Say “Open Safari.” It should open without an approval prompt, and the panel verifies whether Safari became frontmost. If the action needs Accessibility, allow Piplo or Terminal in **System Settings → Privacy & Security → Accessibility**, then retry. Focus a disposable editable document and try “Type hello.” Posted keyboard or pointer events are reported as unverified; posting an event alone does not prove that the app applied it.
5. If Screen Recording was requested, grant it and press **Share display**. Move the mouse to the display you want Piplo to use. Try “Point to Safari’s address bar,” then “Click the address bar.” The first shows an annotation; the second should show a moving Piplo marker with a click ring. Coordinate actions refuse stale frames. Skydive samples at about one frame per second, sends only changes, and requests a new sample after dispatch.
6. The session ends after five minutes without speech, or earlier if provider connection or local spend limits are reached. Piplo reserves against its existing $0.10 daily cap, conservatively meters transcription, and reconciles replies with reported token usage. This is not a provider-side spending limit.

The panel shows the `gpt-4o-transcribe` transcript, with no fixed input language. The panel and stderr report permission and transport failures. Logs prefixed with `Skydive:` do not include the credential, transcript, or audio. Use the offline `--call` mode for scoped desktop commands and `--mic-check 12` to diagnose the local recognizer. When comparing recognition, use direct speech or a second device, not the Mac's own speakers: voice processing is designed to remove acoustic echo.

## Public reference and the implementation gap

[OpenAI's announcement](https://openai.com/index/meet-skydive/), [feature guide](https://learn.chatgpt.com/docs/features/skydive) and [Mac help](https://help.openai.com/en/articles/20001745-using-skydive-on-your-mac) describe a continuously aware assistant, direct manipulation with its own cursor, visual pointing, user override, and review before sensitive effects. The [Realtime WebSocket](https://developers.openai.com/api/docs/guides/realtime-websocket) uses `gpt-realtime-2.1`, server VAD, and 24 kHz mono PCM. The distinct [Responses computer-use guide](https://developers.openai.com/api/docs/guides/tools-computer-use) documents a screenshot/action/readback loop; it does not expose the ChatGPT app's internal Skydive implementation.

[Freefall](https://github.com/walidboulanouar/freefall/tree/2c67a77efcbe2b9241bc88e3819b78595f016530) was reviewed as an MIT-licensed reference. Its OpenAI live backend maintains one WebSocket, sends 24 kHz audio, and replaces old screenshot items with a low-rate stream of new images. Its client keeps capture and pointing separate from dispatch; its live agent checks for stale observations and stops delegated work independently. No Freefall source or assets are included in Piplo.

The model can request app launch, HTTPS navigation, click, double-click, right-click, drag, scroll, pointer movement, read-only pointing, focused Unicode typing, and an allowlist of navigation/editing keys. Ordinary requests can run without confirmation. Piplo checks the recognized request and Accessibility target for indicators of sending, purchasing, deletion, or credential fields. Ambiguous clicks and keys that may submit or delete also require a separate **Yes**; unknown Accessibility targets are refused. This is a conservative heuristic, not a guarantee that every app exposes accurate labels or intent. Keyboard automation is blocked in known terminals and script editors.

When Realtime cannot locate a described control, it can ask the Responses API's `gpt-6.2-sol` computer tool for up to two unmodified left clicks. After each click it waits for a new screenshot from the same display before continuing. The fallback rejects batches, modifiers, safety-check requests, and stale or out-of-bounds coordinates; each click uses the same local policy. A click that needs approval ends automatic continuation. Stop, new speech, and stopping screen sharing cancel the lookup. The final screenshot gives the model a chance to stop but is not independent proof of success.

Realtime can start preparing a reply as soon as the server commits the audio at speech end, without waiting for the separate transcription. Desktop effects still wait for the final transcript and local policy check; Piplo does not act on unfinished speech.
