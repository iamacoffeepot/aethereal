use super::{DOTS, FAINTEST, PULSE_NANOS, STRONGEST, strength};

/// One frame at sixty frames a second, in nanoseconds.
const FRAME_NANOS: u64 = 16_666_667;

#[test]
fn the_dots_breathe_slowly_between_their_bounds_and_the_wave_runs_left_to_right() {
    // Catches a pulse quick enough to read as frantic, a dot that fades out entirely or swells past its strongest, and
    // a wave that runs right to left or moves every dot together.
    let frames = PULSE_NANOS / FRAME_NANOS;
    let mut steepest = 0.0f32;
    for place in 0..DOTS {
        for frame in 0..frames {
            let now = frame * FRAME_NANOS;
            let here = strength(place, now);
            assert!((FAINTEST - 1e-4..=STRONGEST + 1e-4).contains(&here), "dot {place} at {now}: {here}");
            steepest = steepest.max((strength(place, now + FRAME_NANOS) - here).abs());
        }
    }
    assert!(steepest < 0.02, "no dot changes by more than a fiftieth a frame: {steepest}");

    let swells_at = |place: u64| {
        (0..frames).max_by(|a, b| strength(place, a * FRAME_NANOS).total_cmp(&strength(place, b * FRAME_NANOS)))
    };
    let peaks: Vec<Option<u64>> = (0..DOTS).map(swells_at).collect();
    assert!(peaks.windows(2).all(|pair| pair[0] < pair[1]), "each dot swells after the one to its left: {peaks:?}");
}
