use parakeet_rs::{ExecutionConfig, ParakeetEOU, ParakeetEOUHandle};
use std::{path::Path, time::Instant};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let model = std::env::args_os()
        .nth(1)
        .ok_or("provide a Parakeet EOU model directory")?;
    let runtime = std::env::args_os()
        .nth(2)
        .ok_or("provide an ONNX Runtime library path")?;
    let cold = Instant::now();
    let env = parakeet_rs::ort::init_from(Path::new(&runtime))?.build()?;
    let handle = ParakeetEOUHandle::from_pretrained(
        model,
        Some(ExecutionConfig::new().with_environment(env)),
    )?;
    println!("cold_model_load_ms={}", cold.elapsed().as_millis());
    let clips = Path::new(env!("CARGO_MANIFEST_DIR")).join("../clips");
    for name in [
        "december",
        "correction",
        "correction-clear",
        "stop",
        "dictation",
        "noisy",
        "pause",
    ] {
        let mut wav = hound::WavReader::open(clips.join(format!("{name}.wav")))?;
        let spec = wav.spec();
        assert_eq!(
            (spec.sample_rate, spec.channels, spec.bits_per_sample),
            (16_000, 1, 16)
        );
        let mut samples = wav
            .samples::<i16>()
            .map(|x| x.map(|s| f32::from(s) / 32768.))
            .collect::<Result<Vec<_>, _>>()?;
        let mut stream = ParakeetEOU::from_shared(&handle);
        // Supply history before the first voice frame: the streaming implementation needs one second.
        samples.splice(..0, std::iter::repeat_n(0., 16_000));
        samples.resize((samples.len() + 8_000).next_multiple_of(2_560), 0.);
        let mut elapsed = std::time::Duration::ZERO;
        let mut first = None;
        let mut end = None;
        let mut text = String::new();
        for (i, chunk) in samples.chunks(2_560).enumerate() {
            let start = Instant::now();
            let fragment = stream.transcribe(chunk, true)?;
            elapsed += start.elapsed();
            if !fragment.trim().is_empty() {
                let audio_ms = ((i + 1) * 160).saturating_sub(1000);
                if fragment.contains("[EOU]") {
                    end = Some(audio_ms);
                }
                let fragment = fragment.replace("[EOU]", "").replace('▁', " ");
                if !fragment.trim().is_empty() {
                    first.get_or_insert(audio_ms);
                    text.push_str(&fragment);
                }
                if end.is_some() {
                    break;
                }
            }
        }
        println!(
            "{name}: heard={:?} first_audio_ms={first:?} eou_audio_ms={end:?} total_decode_cpu_wall_ms={}",
            text.trim(),
            elapsed.as_millis()
        );
    }
    Ok(())
}
