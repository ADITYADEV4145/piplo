//! Bounded, voice-only messages for the OpenAI Realtime GA WebSocket.

use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

pub const ENDPOINT: &str = "wss://api.openai.com/v1/realtime?model=gpt-realtime-2.1";
pub const SAMPLE_RATE: u32 = 24_000;
pub const MAX_SECONDS: u64 = 25;
pub const MAX_RESPONSES: u8 = 2;

pub fn configure() -> String {
    json!({
        "type": "session.update",
        "session": {
            "type": "realtime",
            "instructions": "You are the Piplo voice preview. Reply briefly. You cannot see the screen or operate the user's computer; do not claim otherwise.",
            "output_modalities": ["audio"],
            "max_output_tokens": 192,
            "tools": [],
            "audio": {
                "input": {
                    "format": {"type": "audio/pcm", "rate": SAMPLE_RATE},
                    "transcription": {"model": "gpt-4o-mini-transcribe"},
                    "turn_detection": {
                        "type": "server_vad", "create_response": false,
                        "interrupt_response": true
                    }
                },
                "output": {"format": {"type": "audio/pcm", "rate": SAMPLE_RATE}, "voice": "marin"}
            }
        }
    }).to_string()
}

pub fn append(samples: &[i16]) -> String {
    let pcm: Vec<_> = samples
        .iter()
        .flat_map(|sample| sample.to_le_bytes())
        .collect();
    json!({"type": "input_audio_buffer.append", "audio": STANDARD.encode(pcm)}).to_string()
}

pub fn respond() -> &'static str {
    r#"{"type":"response.create"}"#
}

pub fn truncate(item_id: &str, played_ms: u64) -> String {
    json!({"type": "conversation.item.truncate", "item_id": item_id,
        "content_index": 0, "audio_end_ms": played_ms})
    .to_string()
}

#[derive(Debug, PartialEq)]
pub enum Event {
    Ignore,
    Ready,
    SpeechStarted,
    Committed,
    UserDelta(String),
    UserDone(String),
    ReplyStarted,
    ReplyAudio(String, Vec<f32>),
    ReplyDelta(String),
    ReplyDone,
    Failed,
}

pub fn event(raw: &str) -> Event {
    let Ok(value) = serde_json::from_str::<Value>(raw) else {
        return Event::Failed;
    };
    let text = |field: &str| value[field].as_str().map(str::to_owned);
    match value["type"].as_str() {
        Some("session.updated") => Event::Ready,
        Some("input_audio_buffer.speech_started") => Event::SpeechStarted,
        Some("input_audio_buffer.committed") => Event::Committed,
        Some("conversation.item.input_audio_transcription.delta") => {
            text("delta").map_or(Event::Failed, Event::UserDelta)
        }
        Some("conversation.item.input_audio_transcription.completed") => {
            text("transcript").map_or(Event::Failed, Event::UserDone)
        }
        Some("response.created") => Event::ReplyStarted,
        Some("response.output_audio.delta") => {
            let (Some(id), Some(pcm)) = (text("item_id"), text("delta")) else {
                return Event::Failed;
            };
            let Ok(bytes) = STANDARD.decode(pcm) else {
                return Event::Failed;
            };
            if bytes.len() % 2 != 0 || bytes.len() > 2 * SAMPLE_RATE as usize {
                return Event::Failed;
            }
            Event::ReplyAudio(
                id,
                bytes
                    .chunks_exact(2)
                    .map(|pair| f32::from(i16::from_le_bytes([pair[0], pair[1]])) / 32768.)
                    .collect(),
            )
        }
        Some("response.output_audio_transcript.delta") => {
            text("delta").map_or(Event::Failed, Event::ReplyDelta)
        }
        Some("response.done") => match value["response"]["status"].as_str() {
            Some("completed" | "cancelled") => Event::ReplyDone,
            _ => Event::Failed,
        },
        Some("error" | "conversation.item.input_audio_transcription.failed") | None => {
            Event::Failed
        }
        _ => Event::Ignore,
    }
}

pub fn stop_word(transcript: &str) -> bool {
    transcript
        .trim()
        .trim_end_matches(['.', '?', '!'])
        .eq_ignore_ascii_case("stop")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voice_session_has_no_tools_and_requires_explicit_response_creation() {
        let settings: Value = serde_json::from_str(&configure()).unwrap();
        assert_eq!(settings["session"]["tools"], json!([]));
        assert_eq!(
            settings["session"]["audio"]["input"]["format"]["rate"],
            24_000
        );
        let vad = &settings["session"]["audio"]["input"]["turn_detection"];
        assert_eq!(vad["create_response"], false);
        assert_eq!(vad["interrupt_response"], true);
    }

    #[test]
    fn sends_little_endian_pcm_and_rejects_invalid_output_audio() {
        let json: Value = serde_json::from_str(&append(&[i16::MIN, 1, 0])).unwrap();
        assert_eq!(
            STANDARD.decode(json["audio"].as_str().unwrap()).unwrap(),
            [0, 128, 1, 0, 0, 0]
        );
        assert_eq!(
            event(r#"{"type":"response.output_audio.delta","item_id":"a","delta":"AIA="}"#),
            Event::ReplyAudio("a".to_owned(), vec![-1.])
        );
        assert_eq!(
            event(r#"{"type":"response.output_audio.delta","item_id":"a","delta":"AA=="}"#),
            Event::Failed
        );
    }

    #[test]
    fn interruption_and_lexical_stop_are_distinct_from_ordinary_audio() {
        assert_eq!(
            event(r#"{"type":"input_audio_buffer.speech_started"}"#),
            Event::SpeechStarted
        );
        assert!(stop_word(" Stop! "));
        assert!(!stop_word("don't stop"));
    }
}
