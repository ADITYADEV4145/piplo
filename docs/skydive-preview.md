# Skydive-style voice preview on macOS

This is a voice-only, opt-in OpenAI Realtime preview, not a replacement for the offline Call. It has no text box, capture of the screen, or computer-control tools. Starting the panel does not turn on the microphone or contact OpenAI. **Start mic** enables both and streams microphone audio to OpenAI; do not use it around private conversations.

```sh
git pull --ff-only
cargo build --release --locked -p piplo-desktop
./target/release/piplo-desktop --skydive
```

Alternatively, open **Skydive voice preview…** in Piplo's menu bar, or press **Control–Shift–V** if macOS let Piplo register the shortcut. The preview uses an existing OpenAI API credential at Keychain service `org.piplo.inference`, account `openai`. It does not create or change the Keychain entry, and it does not require Moonshine. If the microphone prompt appears, grant access and press **Start mic** again. If access was denied, check **System Settings → Privacy & Security → Microphone** for Piplo or the launching terminal.

1. Say “Reply with just the word hello.” Look for the input waveform and the two transcripts, and listen for the reply.
2. In voice-processing mode, speak over a reply. Playback should cut when the server reports speech onset. If voice processing fails, the panel says barge-in is unavailable and gates outgoing microphone audio during replies to avoid a feedback loop.
3. Press **Stop**, use **Escape** in the panel, or press the global **Control–Shift–Period** if registered. These stop capture and queued playback and close the WebSocket without waiting for OpenAI. Saying “stop” also ends capture once the server recognizes it; it is not an offline emergency control and cannot be relied on during gated playback.
4. The preview ends after 25 seconds and allows at most two model responses. Each started connection counts a conservative $0.05 allowance against Piplo's existing $0.10 local daily cloud cap. This is neither an invoice nor a provider-side spending limit.

The panel and stderr report permission and transport failures. Logs prefixed with `Skydive:` do not include the credential, transcript, or audio. Use the offline `--call` mode for scoped desktop commands and `--mic-check 12` to diagnose the local recognizer. When comparing recognition, use direct speech or a second device, not the Mac's own speakers: voice processing is designed to remove acoustic echo.

## Public reference and the implementation gap

[OpenAI's announcement](https://openai.com/index/meet-skydive/), [feature guide](https://learn.chatgpt.com/docs/features/skydive) and [Mac help](https://help.openai.com/en/articles/20001745-using-skydive-on-your-mac) describe a continuously aware assistant, direct manipulation with its own cursor, visual pointing, user override, and review before sensitive effects. The [Realtime WebSocket](https://developers.openai.com/api/docs/guides/realtime-websocket) uses `gpt-realtime-2.1`, server VAD, and 24 kHz mono PCM. The distinct [Responses computer-use guide](https://developers.openai.com/api/docs/guides/tools-computer-use) documents a screenshot/action/readback loop; it does not expose the ChatGPT app's internal Skydive implementation.

[Freefall](https://github.com/walidboulanouar/freefall/tree/2c67a77efcbe2b9241bc88e3819b78595f016530) was reviewed as an MIT-licensed reference. Its OpenAI live backend maintains one WebSocket, sends 24 kHz audio, and replaces old screenshot items with a low-rate stream of new images. Its client keeps capture and pointing separate from dispatch; its live agent checks for stale observations and stops delegated work independently. No Freefall source or assets are included in Piplo.

The next desktop slice is consented capture of a selected window and a read-only pointing overlay using Piplo's existing ScreenCaptureKit and Guide paths. Any desktop execution needs the existing typed allowlist, exact confirmation for sensitive effects, fresh scope/frame checks, and independent result verification. This preview does not act before or after a turn, and does not request Screen Recording or Accessibility permission.
