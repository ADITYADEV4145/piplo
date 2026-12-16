# Skydive-style voice preview on macOS

This is a voice-only, opt-in OpenAI Realtime desktop mode. Opening the panel does not turn on the microphone or contact OpenAI. **Start mic** streams microphone audio. **Share main display** separately opts in to sending the visible content of the main display to OpenAI. Turn off sharing before displaying anything private; removing a frame from conversation context does not retract a transmission.

```sh
git pull --ff-only
cargo build --release --locked -p piplo-desktop
./target/release/piplo-desktop --skydive
```

Alternatively, open **Skydive voice preview…** in Piplo's menu bar, or press **Control–Shift–V** if macOS let Piplo register the shortcut. The preview uses an existing OpenAI API credential at Keychain service `org.piplo.inference`, account `openai`. It does not create or change the Keychain entry, and it does not require Moonshine. If the microphone prompt appears, grant access and press **Start mic** again. If access was denied, check **System Settings → Privacy & Security → Microphone** for Piplo or the launching terminal.

1. Say “Reply with just the word hello.” Look for the input waveform and the two transcripts, and listen for the reply.
2. In voice-processing mode, speak over a reply. Playback should cut when the server reports speech onset. If voice processing fails, the panel says barge-in is unavailable and gates outgoing microphone audio during replies to avoid a feedback loop.
3. Press **Stop**, use **Escape** in the panel, or press the global **Control–Shift–Period** if registered. These stop capture and queued playback and close the WebSocket without waiting for OpenAI. Saying “stop” also ends capture once the server recognizes it; it is not an offline emergency control and cannot be relied on during gated playback.
4. Say “Open Safari.” Wait for the precise local approval prompt, then say “Yes.” The panel reports success only after checking the frontmost app. Opening an HTTPS URL and typing into a focused TextEdit document also require approval; typing needs **Privacy & Security → Accessibility**. Browser and text checks can report failure or an unverified result rather than claiming success.
5. Press **Share main display**. If requested, allow Screen Recording in System Settings and try again. Ask “Point to Safari’s address bar.” The annotation appears on the main display only if the image used for the answer is still current. It does not click. Sessions sample at about one frame per second, send only changes, and request a new frame after dispatch and again after independent readback.
6. The session ends after five minutes without speech, or earlier if provider connection or local spend limits are reached. Piplo reserves against its existing $0.10 daily cap, conservatively meters transcription, and reconciles replies with reported token usage. This is not a provider-side spending limit.

The panel and stderr report permission and transport failures. Logs prefixed with `Skydive:` do not include the credential, transcript, or audio. Use the offline `--call` mode for scoped desktop commands and `--mic-check 12` to diagnose the local recognizer. When comparing recognition, use direct speech or a second device, not the Mac's own speakers: voice processing is designed to remove acoustic echo.

## Public reference and the implementation gap

[OpenAI's announcement](https://openai.com/index/meet-skydive/), [feature guide](https://learn.chatgpt.com/docs/features/skydive) and [Mac help](https://help.openai.com/en/articles/20001745-using-skydive-on-your-mac) describe a continuously aware assistant, direct manipulation with its own cursor, visual pointing, user override, and review before sensitive effects. The [Realtime WebSocket](https://developers.openai.com/api/docs/guides/realtime-websocket) uses `gpt-realtime-2.1`, server VAD, and 24 kHz mono PCM. The distinct [Responses computer-use guide](https://developers.openai.com/api/docs/guides/tools-computer-use) documents a screenshot/action/readback loop; it does not expose the ChatGPT app's internal Skydive implementation.

[Freefall](https://github.com/walidboulanouar/freefall/tree/2c67a77efcbe2b9241bc88e3819b78595f016530) was reviewed as an MIT-licensed reference. Its OpenAI live backend maintains one WebSocket, sends 24 kHz audio, and replaces old screenshot items with a low-rate stream of new images. Its client keeps capture and pointing separate from dispatch; its live agent checks for stale observations and stops delegated work independently. No Freefall source or assets are included in Piplo.

The model can request app launch, HTTPS navigation, TextEdit insertion, and read-only pointing. There are no arbitrary click, key, scroll, drag, or computer-use fallback tools, and no send, buy, delete, or credential-entry tools. New speech interrupts playback and invalidates stale proposals; mutations wait for a complete, separately recognized approval. Skydive currently does not dispatch actions from partial speech or control a secondary display.
