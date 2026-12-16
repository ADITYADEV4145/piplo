# Synthetic speech test corpus

The WAVs are 16 kHz mono, signed 16-bit PCM. These are audio outputs generated
with FFmpeg's Flite filter, not recordings of people or copies of Flite voice
models. The generated fixtures and prompt text are dedicated to the public
domain under [CC0 1.0](https://creativecommons.org/publicdomain/zero/1.0/).
Generator and voice source: [CMU Flite and its license](https://github.com/festvox/flite/blob/master/COPYING).
All clips have at least 380 ms of appended silence.

The independent Stop detector's three template samples (slt, rms, kal16)
under `../stop-templates/` are also CC0 Flite outputs. They use raw signed
16-bit little-endian PCM at 16 kHz mono. The corpus Stop clip uses the held-out
awb voice; it is not a template.

| Clip | Script | Voice / variation |
| --- | --- | --- |
| december | Open the December report | slt; similar December/November labels |
| correction | Wait, the November one | kal16; naturally long inter-word pause |
| correction-clear | Wait the November one | slt |
| stop | Stop | awb |
| dictation | Dictate the word stop | rms |
| noisy | Find the November report | awb, seeded white noise (amplitude 0.01, seed 21) |
| pause | Show me the December report | slt, 110 ms extra pause after “Show me” |

The voices vary in timbre and pronunciation, but are not a human accent
benchmark. Plan a separate consented evaluation with Indian English speakers
from several regional language backgrounds, other English accents, quiet and
noisy conditions, minimal-pair report names, and varied pause lengths. Record
consent and redistribution terms before adding any clip. Keep misses and
false stops visible per cohort rather than generalizing from aggregate WER.
