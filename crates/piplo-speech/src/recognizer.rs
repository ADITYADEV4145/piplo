use burn::tensor::Device;
use speech_to_text::{Moonshine as Model, MoonshineOpts};
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

pub struct Moonshine(Model);

impl Moonshine {
    pub fn load(dir: &Path) -> Result<Self, String> {
        let config =
            bounded_read(&dir.join("config.json"), 64 * 1024).map_err(|e| e.to_string())?;
        let tokenizer = bounded_read(&dir.join("tokenizer.json"), 8 * 1024 * 1024)
            .map_err(|e| e.to_string())?;
        let weights = bounded_read(&dir.join("model.safetensors"), 128 * 1024 * 1024)
            .map_err(|e| e.to_string())?;
        let config = std::str::from_utf8(&config).map_err(|e| e.to_string())?;
        let tokenizer = std::str::from_utf8(&tokenizer).map_err(|e| e.to_string())?;
        Model::load(
            &Device::flex(),
            config,
            &weights,
            tokenizer,
            MoonshineOpts::default(),
        )
        .map(Self)
        .map_err(|e| e.to_string())
    }

    /// Decode one bounded prefix or complete utterance. This does not maintain streaming model state.
    pub fn decode(&self, pcm: &[f32]) -> Result<String, String> {
        if pcm.len() < 3_200 || pcm.len() > 16_000 * 8 {
            return Err("Moonshine expects 0.2–8 seconds of 16 kHz mono samples".into());
        }
        pollster::block_on(self.0.transcribe(pcm))
            .map(|result| result.text)
            .map_err(|e| e.to_string())
    }

    pub fn decode_endpoint(&self, pcm: &[f32]) -> Result<String, String> {
        let text = self.decode(pcm)?;
        if crate::complete_endpoint(&text) {
            return Ok(text);
        }
        self.recover_pause(pcm, text)
    }

    fn recover_pause(&self, pcm: &[f32], text: String) -> Result<String, String> {
        // Retry across the longest internal pause. Both sides are decoded from
        // the same audio; an incomplete prefix never authorizes a report.
        let mut voice_end = None;
        let mut gap = 0;
        let mut split = None;
        for (i, chunk) in pcm.chunks_exact(160).enumerate() {
            if chunk.iter().map(|s| s * s).sum::<f32>() / 160. >= 0.014_f32.powi(2) {
                if let Some(end) = voice_end
                    && i - end >= 19
                    && i - end > gap
                {
                    gap = i - end;
                    split = Some((end, i));
                }
                voice_end = Some(i + 1);
            }
        }
        if let Some((end, start)) = split {
            let prefix = self.decode(&pcm[..(end + 18) * 160])?;
            if matches!(crate::parse(&prefix), crate::Command::Choose)
                || matches!(
                    prefix
                        .trim_end_matches(['.', '?', '!'])
                        .to_ascii_lowercase()
                        .as_str(),
                    "show me" | "open" | "find"
                )
            {
                let suffix = self.decode(&pcm[(start - 18) * 160..])?;
                let joined = format!("{} {}", prefix.trim_end_matches(['.', '?', '!']), suffix);
                if crate::complete_endpoint(&joined) {
                    return Ok(joined);
                }
            }
        }
        Ok(text)
    }

    pub fn decode_candidate(&self, pcm: &[f32]) -> Result<String, String> {
        let text = self.decode(pcm)?;
        if !crate::complete_endpoint(&text)
            && let Some(first) = pcm.chunks_exact(160).position(|chunk| {
                chunk.iter().map(|s| s * s).sum::<f32>() / 160. >= 0.014_f32.powi(2)
            })
            && first > 4
            && pcm.len() - (first - 4) * 160 >= 3_200
        {
            let retry = self.decode(&pcm[(first - 4) * 160..])?;
            if crate::complete_endpoint(&retry) {
                return Ok(retry);
            }
        }
        if !crate::complete_endpoint(&text) {
            return self.recover_pause(pcm, text);
        }
        Ok(text)
    }
}

fn bounded_read(path: &Path, maximum: usize) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take(maximum as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > maximum {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "model file exceeds supported size",
        ));
    }
    Ok(bytes)
}
