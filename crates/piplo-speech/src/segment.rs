use piplo_audio::SPEECH_RATE;
use std::time::Instant;

const FRAME: usize = SPEECH_RATE as usize / 100;
const MAX: usize = SPEECH_RATE as usize * 8;
const END_FRAMES: u16 = 18;
const CONTINUATION_END_FRAMES: u16 = 12;
const EXTENDED_END_FRAMES: u16 = 65;

pub enum Segment<'a> {
    Onset,
    Continued,
    Partial {
        audio: &'a [f32],
        last_voice: Instant,
    },
    Candidate {
        audio: &'a [f32],
        last_voice: Instant,
    },
    End {
        audio: &'a [f32],
        last_voice: Instant,
    },
}

pub struct Segmenter {
    samples: Vec<f32>,
    energy: f32,
    silence: u16,
    remaining: usize,
    voiced: u16,
    continued: bool,
    last_voice: Option<Instant>,
}

impl Default for Segmenter {
    fn default() -> Self {
        Self {
            samples: Vec::with_capacity(MAX),
            energy: 0.,
            silence: 0,
            remaining: FRAME,
            voiced: 0,
            continued: false,
            last_voice: None,
        }
    }
}

impl Segmenter {
    pub fn push(&mut self, value: f32, at: Instant, mut emit: impl FnMut(Segment<'_>)) {
        self.samples.push(value);
        self.energy += value * value;
        self.remaining -= 1;
        if self.remaining != 0 {
            return;
        }
        let active = self.energy / FRAME as f32 >= 0.014_f32.powi(2);
        let endpoint = if self.continued {
            CONTINUATION_END_FRAMES
        } else {
            END_FRAMES
        };
        self.energy = 0.;
        self.remaining = FRAME;
        if active {
            if self.silence >= endpoint && self.voiced >= 5 {
                self.continued = true;
                emit(Segment::Continued);
            }
            self.silence = 0;
            self.voiced += 1;
            self.last_voice = Some(at);
            if self.voiced == 3 {
                emit(Segment::Onset);
            }
        } else {
            self.silence += 1;
        }
        if self.samples.len() == MAX || self.silence >= EXTENDED_END_FRAMES {
            self.finish(emit);
        } else if self.silence == endpoint
            && self.voiced >= 5
            && self.samples.len() >= 3_200
            && let Some(last_voice) = self.last_voice
        {
            emit(Segment::Candidate {
                audio: &self.samples,
                last_voice,
            });
        } else if self.voiced >= 15
            && self.samples.len().is_multiple_of(SPEECH_RATE as usize / 2)
            && let Some(last_voice) = self.last_voice
        {
            emit(Segment::Partial {
                audio: &self.samples,
                last_voice,
            });
        }
    }

    pub fn clear(&mut self) {
        self.finish(|_| {});
    }

    pub fn finish(&mut self, mut emit: impl FnMut(Segment<'_>)) {
        if let Some(last_voice) = self.last_voice
            && self.voiced >= 5
            && self.samples.len() >= 3_200
        {
            emit(Segment::End {
                audio: &self.samples,
                last_voice,
            });
        }
        self.samples.fill(0.);
        self.samples.clear();
        self.energy = 0.;
        self.silence = 0;
        self.remaining = FRAME;
        self.voiced = 0;
        self.continued = false;
        self.last_voice = None;
    }
}

impl Drop for Segmenter {
    fn drop(&mut self) {
        self.samples.fill(0.);
    }
}
