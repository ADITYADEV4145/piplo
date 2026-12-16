use piplo_speech::{Segment, Segmenter};
use std::time::{Duration, Instant};

#[test]
fn silence_cannot_create_a_command_and_endpoint_delay_is_measured_from_last_voice() {
    let start = Instant::now();
    let mut segmenter = Segmenter::default();
    for i in 0..16_000 {
        segmenter.push(0.0, start + Duration::from_nanos(i * 62_500), |_| {
            panic!("silence must not emit an event");
        });
    }
    let mut onset = 0;
    let mut endpoint = None;
    for i in 0..16_000 {
        let at = start + Duration::from_secs(1) + Duration::from_nanos(i * 62_500);
        segmenter.push(if i < 8_000 { 0.1 } else { 0.0 }, at, |event| match event {
            Segment::Onset => onset += 1,
            Segment::Candidate { last_voice, .. } => endpoint = Some(at - last_voice),
            Segment::Partial { .. } | Segment::Continued | Segment::End { .. } => {}
        });
    }
    assert_eq!(onset, 1);
    assert_eq!(endpoint, Some(Duration::from_millis(180)));
}

#[test]
fn unresolved_candidate_keeps_both_sides_of_an_internal_pause() {
    let mut segmenter = Segmenter::default();
    let start = Instant::now();
    let mut result = None;
    let mut continued = 0;
    for i in 0..20_800 {
        let sample = if i < 4_000 {
            0.1
        } else if (8_000..10_400).contains(&i) {
            -0.1
        } else {
            0.
        };
        segmenter.push(
            sample,
            start + Duration::from_nanos(i * 62_500),
            |event| match event {
                Segment::Continued => continued += 1,
                Segment::End { audio, .. } => result = Some((audio[0], audio[8_000])),
                _ => {}
            },
        );
    }
    assert_eq!(continued, 1);
    assert_eq!(result, Some((0.1, -0.1)));
}
