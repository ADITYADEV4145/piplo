use piplo_audio::*;
use std::time::{Duration, Instant};

#[test]
fn bounded_ring_counts_overflow_leaves_gap_and_clears_after_stop() {
    let (mut input, mut drain) = channel(2);
    let start = Instant::now();
    input.write(&[1., -1., 0.5, 0.5, 0.2, 0.4], 2, 16_000, start, |x| x);
    assert_eq!(drain.overflowed(), 1);
    let first = drain.next_frame().unwrap();
    assert_eq!((first.value, first.sequence, first.at), (0., 0, start));
    assert_eq!(drain.next_frame().unwrap().value, 0.5);
    input.write(
        &[0.3],
        1,
        16_000,
        start + Duration::from_nanos(187_500),
        |x| x,
    );
    assert_eq!(drain.next_frame().unwrap().sequence, 3);
    input.write(
        &[0.3],
        1,
        16_000,
        start + Duration::from_nanos(250_000),
        |x| x,
    );
    drain.clear();
    assert!(drain.next_frame().is_none());
}

#[test]
fn resamples_across_chunk_boundaries_and_invalidates_bluetooth_rate_change() {
    let (mut input, mut drain) = channel(16);
    let start = Instant::now();
    input.write(&[0., 0.25, 0.5], 1, 32_000, start, |x| x);
    input.write(
        &[0.75, 1.],
        1,
        32_000,
        start + Duration::from_nanos(93_750),
        |x| x,
    );
    let mut resampler = Resampler::default();
    let mut output = Vec::new();
    while let Some(frame) = drain.next_frame() {
        assert!(resampler.push(frame, |value, at| output.push((value, at - start))));
    }
    assert_eq!(
        output,
        [
            (0., Duration::ZERO),
            (0.5, Duration::from_nanos(62_500)),
            (1., Duration::from_nanos(125_000))
        ]
    );
    input.write(
        &[0.9],
        1,
        48_000,
        start + Duration::from_nanos(156_250),
        |x| x,
    );
    assert!(!resampler.push(drain.next_frame().unwrap(), |_, _| panic!(
        "cross-device frame"
    )));
}

#[test]
fn waveform_shows_recent_real_magnitudes() {
    let mut wave = Waveform::default();
    for _ in 0..400 {
        wave.push(-0.75);
    }
    wave.push(0.25);
    assert_eq!(&wave.values()[22..], [0.75, 0.25]);
}
