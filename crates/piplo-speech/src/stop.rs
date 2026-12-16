const HOP: usize = 160;
const MAX_FRAMES: usize = 52;
const BANDS: [f32; 10] = [
    250., 400., 630., 990., 1_450., 2_050., 2_850., 3_750., 4_950., 6_400.,
];
type Feature = [f32; BANDS.len()];

pub struct StopDetector {
    templates: [Vec<Feature>; 3],
    coefficients: Feature,
}

impl Default for StopDetector {
    fn default() -> Self {
        let coefficients = BANDS.map(|f| 2. * (std::f32::consts::TAU * f / 16_000.).cos());
        let templates = [
            include_bytes!("../stop-templates/slt.pcm").as_slice(),
            include_bytes!("../stop-templates/rms.pcm").as_slice(),
            include_bytes!("../stop-templates/kal16.pcm").as_slice(),
        ]
        .map(|bytes| {
            let pcm: Vec<_> = bytes
                .chunks_exact(2)
                .map(|s| f32::from(i16::from_le_bytes([s[0], s[1]])) / 32768.)
                .collect();
            features(&pcm, &coefficients).unwrap_or_default()
        });
        Self {
            templates,
            coefficients,
        }
    }
}

impl StopDetector {
    /// Match an entire short utterance, never a substring of a dictation.
    pub fn detects(&self, pcm: &[f32]) -> bool {
        let Some(actual) = features(pcm, &self.coefficients) else {
            return false;
        };
        self.templates.iter().any(|template| {
            !template.is_empty()
                && actual.len().abs_diff(template.len()) <= 26
                && distance(template, &actual) < 0.20
        })
    }
}

fn features(pcm: &[f32], coefficients: &Feature) -> Option<Vec<Feature>> {
    let active =
        |frame: &[f32]| frame.iter().map(|x| x * x).sum::<f32>() / HOP as f32 >= 0.009_f32.powi(2);
    let start = pcm.chunks_exact(HOP).position(active)?;
    let end = pcm.chunks_exact(HOP).rposition(active)? + 1;
    if !(15..=MAX_FRAMES).contains(&(end - start)) {
        return None;
    }
    Some(
        pcm[start * HOP..end * HOP]
            .chunks_exact(HOP)
            .map(|frame| {
                let mut output = coefficients.map(|coefficient| {
                    let mut prev = 0.;
                    let mut prev2 = 0.;
                    for (i, &x) in frame.iter().enumerate() {
                        let window = i.min(HOP - i) as f32 / (HOP / 2) as f32;
                        let next = x * window + coefficient * prev - prev2;
                        prev2 = prev;
                        prev = next;
                    }
                    (prev * prev + prev2 * prev2 - coefficient * prev * prev2)
                        .max(1e-6)
                        .ln()
                });
                let average = output.iter().sum::<f32>() / output.len() as f32;
                output.iter_mut().for_each(|value| *value -= average);
                let norm = output.iter().map(|v| v * v).sum::<f32>().sqrt().max(1e-6);
                output.map(|value| value / norm)
            })
            .collect(),
    )
}

fn distance(a: &[Feature], b: &[Feature]) -> f32 {
    let mut row = [f32::INFINITY; MAX_FRAMES + 1];
    row[0] = 0.;
    for af in a {
        let mut diag = std::mem::replace(&mut row[0], f32::INFINITY);
        for (i, bf) in b.iter().enumerate() {
            let cost = af.iter().zip(bf).map(|(x, y)| (x - y).powi(2)).sum::<f32>() / 2.;
            let next = cost + diag.min(row[i]).min(row[i + 1]);
            diag = std::mem::replace(&mut row[i + 1], next);
        }
    }
    row[b.len()] / a.len().max(b.len()) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_a_held_out_stop_voice_without_matching_dictation() {
        let detector = StopDetector::default();
        let pcm = |wav: &[u8]| {
            let offset = wav.windows(4).position(|x| x == b"data").unwrap() + 8;
            wav[offset..]
                .chunks_exact(2)
                .map(|x| f32::from(i16::from_le_bytes([x[0], x[1]])) / 32768.)
                .collect::<Vec<_>>()
        };
        let stop = pcm(include_bytes!("../clips/stop.wav"));
        assert!(detector.detects(&stop));
        assert!(!detector.detects(&pcm(include_bytes!("../clips/dictation.wav"))));
        let paused_phrase = pcm(include_bytes!("../clips/pause.wav"));
        assert!(!detector.detects(&paused_phrase[..16_000]));
        assert!(!detector.detects(&[0.; 16_000]));
    }
}
