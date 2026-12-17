use super::{PLAYOUT_MAX_S, Playout};

fn frames(n: usize, base: f32) -> Vec<f32> {
    (0..n * 2).map(|i| base + i as f32).collect()
}

#[test]
fn a_buffer_takes_what_was_pushed_in_order() {
    let mut p = Playout::new(48_000);
    assert_eq!(p.rate(), 48_000);
    assert_eq!(p.frames(), 0);
    p.push(1_000, &frames(3, 0.0));
    p.push(2_000, &frames(2, 100.0));
    assert_eq!(p.frames(), 5);
    assert_eq!(p.produced(), 5);
    let mut out = vec![9.0];
    assert_eq!(p.take(4, &mut out), 4);
    assert_eq!(out, vec![0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 100.0, 101.0]);
    assert_eq!(p.consumed(), 4);
    assert_eq!(p.frames(), 1);
    assert_eq!(p.take(9, &mut out), 1);
    assert_eq!(out, vec![102.0, 103.0]);
    assert_eq!(p.take(1, &mut out), 0);
    assert!(out.is_empty());
}

#[test]
fn the_depth_is_frames_over_the_rate() {
    let mut p = Playout::new(44_100);
    p.push(0, &frames(4_410, 0.0));
    assert!((p.depth_s() - 0.1).abs() < 1e-12);
}

#[test]
fn a_half_frame_and_an_empty_chunk_are_ignored() {
    let mut p = Playout::new(48_000);
    p.push(5, &[1.0]);
    assert_eq!(p.frames(), 0);
    assert_eq!(p.ts_at(0), None);
    p.push(7, &[1.0, 2.0, 3.0]);
    assert_eq!(p.frames(), 1);
    assert_eq!(p.ts_at(0), Some(7));
}

#[test]
fn a_frame_is_named_by_its_chunk_stamp_plus_its_offset() {
    let mut p = Playout::new(48_000);
    p.push(10_000, &frames(480, 0.0));
    p.push(20_000, &frames(480, 0.0));
    assert_eq!(p.ts_at(0), Some(10_000));
    assert_eq!(p.ts_at(240), Some(15_000));
    assert_eq!(p.ts_at(479), Some(10_000 + 479 * 1_000_000 / 48_000));
    assert_eq!(p.ts_at(480), Some(20_000));
    assert_eq!(p.ts_at(500), Some(20_000 + 20 * 1_000_000 / 48_000));
    assert_eq!(p.ts_at(960), None);
    assert_eq!(p.ts_at(10_000), None);
}

#[test]
fn consumed_chunks_are_forgotten_but_one_back_stays_named() {
    let mut p = Playout::new(48_000);
    for k in 0..5 {
        p.push(k * 10_000, &frames(100, 0.0));
    }
    assert_eq!(p.skip(250), 250);
    // The buffer starts in chunk 2 (frames 200..300): chunk 1 is still named.
    assert_eq!(p.ts_at(150), Some(10_000 + 50 * 1_000_000 / 48_000));
    assert_eq!(p.ts_at(250), Some(20_000 + 50 * 1_000_000 / 48_000));
    // Chunk 0 is gone: frame 50 is named by no chunk now.
    assert_eq!(p.ts_at(50), None);
    assert_eq!(p.skip(1_000), 250);
    assert_eq!(p.consumed(), 500);
    assert_eq!(p.frames(), 0);
}

#[test]
fn a_chunk_exactly_at_the_buffer_start_drops_the_ones_two_back() {
    let mut p = Playout::new(48_000);
    for k in 0..4 {
        p.push(k * 10_000, &frames(100, 0.0));
    }
    p.skip(200);
    // Chunk 2 starts at the buffer's first frame: chunks 1 and 2 are kept.
    assert_eq!(p.ts_at(199), Some(10_000 + 99 * 1_000_000 / 48_000));
    assert_eq!(p.ts_at(99), None);
}

#[test]
fn a_full_buffer_drops_its_oldest_frames() {
    let rate = 1_000;
    let mut p = Playout::new(rate);
    let max = (PLAYOUT_MAX_S * u64::from(rate)) as usize;
    p.push(0, &frames(max, 0.0));
    assert_eq!(p.overflow_frames(), 0);
    p.push(5_000_000, &frames(3, 0.5));
    assert_eq!(p.frames(), max);
    assert_eq!(p.overflow_frames(), 3);
    assert_eq!(p.consumed(), 3);
    let mut out = Vec::new();
    p.take(1, &mut out);
    assert_eq!(out, vec![6.0, 7.0]);
}

#[test]
fn filled_silence_plays_like_sound_and_goes_back_while_unplayed() {
    let mut p = Playout::new(48_000);
    p.push(10_000, &frames(480, 1.0));
    p.push_silence(20_000, 480);
    p.push_silence(30_000, 480);
    assert_eq!((p.frames(), p.produced()), (1_440, 1_440));
    assert_eq!(p.ts_at(960), Some(30_000));
    // The sound was late: 700 frames of the fill go, off the end.
    assert_eq!(p.take_back(700), 700);
    assert_eq!((p.frames(), p.produced()), (740, 740));
    assert_eq!(p.ts_at(740), None);
    p.push(25_000, &frames(1, 5.0));
    assert_eq!(p.ts_at(740), Some(25_000));
    let mut out = Vec::new();
    p.take(741, &mut out);
    // Hard edges nowhere: the sound before the fill ends at 0 and the sound
    // after it starts at 0.
    assert_eq!(&out[958..962], &[0.0; 4]);
    assert_eq!(&out[1_480..], &[0.0, 0.0]);
}

#[test]
fn the_edges_of_a_fill_fade_over_5_ms() {
    let mut p = Playout::new(48_000);
    p.push(0, &[1.0; 2 * 480]);
    p.push_silence(0, 100);
    p.push_silence(0, 100);
    // The fade-in runs on over short chunks.
    p.push(0, &[1.0; 2 * 100]);
    p.push(0, &[1.0; 2 * 380]);
    let mut out = Vec::new();
    p.take(2_000, &mut out);
    let left: Vec<f32> = out.as_chunks::<2>().0.iter().map(|f| f[0]).collect();
    assert_eq!(left[239], 1.0);
    for k in 0..240 {
        let gain = (239 - k) as f32 / 240.0;
        assert!((left[240 + k] - gain).abs() < 1e-6, "out {k}");
        let gain = k as f32 / 240.0;
        assert!((left[680 + k] - gain).abs() < 1e-6, "in {k}");
    }
    assert!(left[480..680].iter().all(|&x| x == 0.0));
    assert!(left[920..].iter().all(|&x| x == 1.0));
    assert!(out.as_chunks::<2>().0.iter().all(|f| f[0] == f[1]));
}

#[test]
fn a_fill_taken_back_whole_leaves_the_sound_as_it_was() {
    let mut p = Playout::new(48_000);
    p.push(0, &frames(480, 1.0));
    p.skip(100);
    p.push_silence(0, 200);
    assert_eq!(p.take_back(150), 150);
    assert_eq!(p.take_back(50), 50);
    p.push(0, &frames(10, 961.0));
    let mut out = Vec::new();
    p.take(1_000, &mut out);
    let was: Vec<f32> = (200..980).map(|i| 1.0 + i as f32).collect();
    assert_eq!(out, was);
}

#[test]
fn a_fill_taken_back_while_its_fade_plays_fades_the_late_sound_in() {
    let mut p = Playout::new(48_000);
    p.push(0, &[1.0; 2 * 480]);
    p.push_silence(0, 200);
    p.skip(300); // 60 frames into the fade-out
    assert_eq!(p.take_back(200), 200);
    p.push(0, &[1.0; 2 * 480]);
    let mut out = Vec::new();
    p.take(1_000, &mut out);
    let steps = out
        .as_chunks::<2>()
        .0
        .windows(2)
        .map(|w| (w[1][0] - w[0][0]).abs());
    assert!(steps.fold(0.0, f32::max) < 1.1 / 240.0, "no jump");
    assert_eq!(out[out.len() - 1], 1.0);
}

#[test]
fn a_fill_into_an_empty_buffer_is_plain_silence() {
    let mut p = Playout::with_epoch(48_000, 7);
    assert_eq!(p.epoch(), 7);
    p.push_silence(0, 10);
    assert_eq!(p.take_back(10), 10);
    p.push(0, &[1.0; 4]);
    let mut out = Vec::new();
    p.take(10, &mut out);
    assert_eq!(out, vec![1.0; 4], "nothing was filled: no fade");
}

#[test]
fn sound_is_never_taken_back() {
    let mut p = Playout::new(48_000);
    p.push(0, &frames(100, 1.0));
    assert_eq!(p.take_back(50), 0, "no fill");
    p.push_silence(0, 30);
    assert_eq!(p.take_back(50), 30, "only the fill");
    assert_eq!(p.take_back(50), 0);
    p.push_silence(0, 30);
    p.push(0, &frames(10, 1.0));
    assert_eq!(p.take_back(50), 0, "sound came after the fill");
    assert_eq!(p.frames(), 140);
}

#[test]
fn silence_already_played_cannot_go_back() {
    let mut p = Playout::new(48_000);
    p.push_silence(0, 100);
    p.skip(80);
    assert_eq!(p.take_back(100), 20);
    assert_eq!((p.frames(), p.produced(), p.consumed()), (0, 80, 80));
}

#[test]
fn a_fill_into_a_nearly_empty_buffer_is_reported_once_unless_taken_back() {
    let ran_out = |left: usize, back: usize| {
        let mut p = Playout::new(48_000);
        p.push(0, &[1.0; 2 * 1_000]);
        p.skip(1_000 - left);
        p.push_silence(0, 50);
        p.take_back(back);
        (p.take_ran_out(), p.take_ran_out())
    };
    assert_eq!(ran_out(239, 0), (true, false));
    assert_eq!(ran_out(240, 0), (false, false), "5 ms fade");
    assert_eq!(ran_out(239, 49), (true, false), "silence stays");
    assert_eq!(ran_out(239, 50), (false, false), "the sound goes on");
    // A track quiet from the start ran out of nothing.
    let mut p = Playout::new(48_000);
    p.push_silence(0, 50);
    assert!(!p.take_ran_out());
}

#[test]
fn a_splice_fades_the_sound_before_it_out_and_the_next_push_in() {
    // 44.1 kHz: EDGE_US (5 ms) is 220 frames
    let mut p = Playout::new(44_100);
    p.push(0, &vec![1.0; 2 * 1_000]);
    p.splice();
    p.push(30_000, &vec![1.0; 2 * 300]);
    let mut out = Vec::new();
    p.take(1_300, &mut out);
    let left: Vec<f32> = out.as_chunks::<2>().0.iter().map(|f| f[0]).collect();
    // untouched before the edge, then 219/220 … 0/220 down to the splice
    assert_eq!(left[779], 1.0);
    assert_eq!(left[780], 219.0 / 220.0);
    assert_eq!(left[999], 0.0);
    // the next push rises from 0 over the same 220 frames
    assert_eq!((left[1_000], left[1_001]), (0.0, 1.0 / 220.0));
    assert_eq!(left[1_220], 1.0);
}
