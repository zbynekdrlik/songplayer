//! #215: the pure transition layer — the spec (setting / fallback), the
//! window's grid indices and its cue (the gate that waits for the incoming
//! source's first live pair), the Q8 picture weight, the equal-power gain
//! curve and the audio mix. Exact values, so every arithmetic mutant dies.
//! Wired via `#[cfg(test)] #[path = "program_transition_tests.rs"] mod tests;`.

use super::*;
use sp_core::genlock::{GENLOCK_GRID_FPS, floor_boundary_100ns, strict_next_boundary_100ns};
use sp_ndi::AudioFrame;
use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, PI};

/// 2026-09 in 100 ns since the epoch — exactly on a second (slot 0).
const T0: i64 = 17_900_000_000_000_000;

/// The k-th grid boundary after `floor(T0)`.
fn b(k: usize) -> i64 {
    let mut x = floor_boundary_100ns(T0, GENLOCK_GRID_FPS);
    for _ in 0..k {
        x = strict_next_boundary_100ns(x, GENLOCK_GRID_FPS);
    }
    x
}

#[test]
fn a_duration_rounds_to_the_nearest_whole_slot_at_least_one_at_most_ten_seconds() {
    assert_eq!(slots_for_ms(300), 9, "the design example: 300 ms = 9 slots");
    assert_eq!(slots_for_ms(1000), 30);
    assert_eq!(slots_for_ms(49), 1, "1.47 slots");
    assert_eq!(slots_for_ms(50), 2, "1.5 slots rounds up");
    assert_eq!(slots_for_ms(83), 2, "2.49 slots");
    assert_eq!(slots_for_ms(84), 3, "2.52 slots");
    assert_eq!(slots_for_ms(16), 1, "0.48 slots is still one slot");
    assert_eq!(slots_for_ms(0), 1);
    assert_eq!(slots_for_ms(10_000), 300);
    assert_eq!(slots_for_ms(10_017), 300, "300.51 slots is capped");
    assert_eq!(slots_for_ms(u32::MAX), MAX_TRANSITION_SLOTS);
    assert_eq!(MAX_TRANSITION_SLOTS, 300);
    assert_eq!(
        slots_for_ms(sp_core::config::MAX_PROGRAM_TRANSITION_MS),
        MAX_TRANSITION_SLOTS,
        "the Nastavenia maximum is exactly the longest window"
    );
}

#[test]
fn a_fade_carries_its_duration_and_slots_and_a_cut_has_none() {
    let fade = TransitionSpec::fade(300, SpecSource::Fallback);
    assert_eq!(
        (fade.kind, fade.duration_ms, fade.n_slots, fade.source),
        (TransitionKind::Fade, 300, 9, SpecSource::Fallback)
    );
    let cut = TransitionSpec::cut(SpecSource::Setting);
    assert_eq!(
        (cut.kind, cut.duration_ms, cut.n_slots, cut.source),
        (TransitionKind::Cut, 0, 0, SpecSource::Setting)
    );
}

/// #221 L5: the operator's choice, else the default fade of the setting's
/// length — never cg OBS's transition any more.
#[test]
fn the_setting_chooses_and_none_is_the_default_fade() {
    assert_eq!(
        effective_spec(Some(TransitionMode::Fade), 400),
        TransitionSpec::fade(400, SpecSource::Setting)
    );
    assert_eq!(
        effective_spec(Some(TransitionMode::Cut), 400),
        TransitionSpec::cut(SpecSource::Setting)
    );
    assert_eq!(
        effective_spec(None, 400),
        TransitionSpec::fade(400, SpecSource::Fallback)
    );
    assert_eq!(effective_spec(None, 400).n_slots, 12, "400 ms → 12 slots");
}

#[test]
fn the_transition_setting_parses_fade_and_cut_else_none() {
    assert_eq!(
        TransitionMode::parse(Some("fade")),
        Some(TransitionMode::Fade)
    );
    assert_eq!(
        TransitionMode::parse(Some(" cut ")),
        Some(TransitionMode::Cut)
    );
    assert_eq!(
        TransitionMode::parse(Some("obs")),
        None,
        "the retired follow"
    );
    assert_eq!(TransitionMode::parse(Some("wipe")), None);
    assert_eq!(
        TransitionMode::parse(Some("Fade")),
        None,
        "exact words only"
    );
    assert_eq!(TransitionMode::parse(None), None);
}

#[test]
fn a_window_spans_exactly_its_slots_and_is_served_boundary_by_boundary() {
    let w = Window::new(
        Some(1),
        2,
        b(3),
        &TransitionSpec::fade(300, SpecSource::Setting),
    );
    assert_eq!((w.from, w.to, w.kind), (Some(1), 2, TransitionKind::Fade));
    assert_eq!((w.start_100ns, w.n_slots, w.end_100ns), (b(3), 9, b(12)));
    assert_eq!(
        (w.cut_100ns, w.cue),
        (b(3), Cue::Open),
        "an open window starts mixing on its cut boundary"
    );
    assert_eq!(w.slot(b(2)), None, "before the window");
    for k in 0..9 {
        assert_eq!(w.slot(b(3 + k)), Some(k as u32), "slot of b({})", 3 + k);
    }
    assert_eq!(w.slot(b(12)), None, "the end is exclusive");
    assert_eq!(w.served(None), 0);
    assert_eq!(w.served(Some(b(1))), 0);
    assert_eq!(w.served(Some(b(2))), 0);
    assert_eq!(w.served(Some(b(3))), 1);
    assert_eq!(w.served(Some(b(7))), 5);
    assert_eq!(w.served(Some(b(11))), 9);
    assert_eq!(w.served(Some(b(40))), 9);

    let mut cut_short = w;
    cut_short.truncate(b(6));
    assert_eq!(cut_short.end_100ns, b(6));
    assert_eq!(cut_short.slot(b(5)), Some(2));
    assert_eq!(cut_short.slot(b(6)), None);
    assert_eq!(cut_short.served(Some(b(40))), 3);
    assert_eq!(cut_short.n_slots, 9, "the curve keeps its length");
    cut_short.truncate(b(9));
    assert_eq!(cut_short.end_100ns, b(6), "a truncation never extends");

    let cut = Window::new(Some(1), 2, b(3), &TransitionSpec::cut(SpecSource::Setting));
    assert_eq!(
        (cut.kind, cut.n_slots, cut.end_100ns),
        (TransitionKind::Cut, 0, b(3))
    );
    assert_eq!(cut.slot(b(3)), None, "a cut mixes no boundary");
    assert_eq!(cut.served(Some(b(40))), 0);
}

#[test]
fn the_picture_weight_is_the_slots_midpoint_fraction() {
    assert_eq!(Q8_ONE, 256);
    assert_eq!(weight_q8(0, 1), 128, "one slot: half and half");
    assert_eq!(weight_q8(0, 2), 64);
    assert_eq!(weight_q8(1, 2), 192);
    assert_eq!(weight_q8(0, 9), 14);
    assert_eq!(weight_q8(3, 9), 100);
    assert_eq!(weight_q8(4, 9), 128, "the middle slot of nine");
    assert_eq!(weight_q8(8, 9), 242);
    assert_eq!(weight_q8(0, 0), 128, "no slots counts as one");
    assert_eq!(weight_q8(20, 2), 256, "never past all-`to`");
}

#[test]
fn the_crossfade_is_equal_power_at_every_sample_of_a_window() {
    let total = 9 * 1600;
    for j in 0..total {
        let (f, t) = crossfade_gains(j, total);
        let power = f * f + t * t;
        assert!((power - 1.0).abs() < 1e-6, "sample {j}: power {power}");
        assert!(f >= 0.0 && t >= 0.0, "sample {j}: never a phase flip");
    }
}

#[test]
fn the_gain_curve_steps_evenly_across_boundary_edges() {
    let total = 9 * 1600u64;
    let step = FRAC_PI_2 / total as f64;
    let theta = |j: u64| {
        let (c, s) = crossfade_gains(j, total);
        f64::from(s).atan2(f64::from(c))
    };
    for k in 1..9u64 {
        let edge = k * 1600;
        let d = theta(edge) - theta(edge - 1);
        assert!(
            (d - step).abs() < 1e-6,
            "boundary edge {k}: θ steps {d}, not {step}"
        );
    }
    assert!(
        (theta(0) - step / 2.0).abs() < 1e-6,
        "starts next to all-`from`"
    );
    assert!(
        (theta(total - 1) - (FRAC_PI_2 - step / 2.0)).abs() < 1e-6,
        "ends next to all-`to`"
    );
}

#[test]
fn the_gains_are_exact_on_short_windows() {
    let quarter = (FRAC_PI_4.cos() as f32, FRAC_PI_4.sin() as f32);
    assert_eq!(crossfade_gains(0, 1), quarter, "one sample sits at θ = π/4");
    assert_eq!(
        crossfade_gains(0, 2),
        ((PI / 8.0).cos() as f32, (PI / 8.0).sin() as f32)
    );
    assert_eq!(
        crossfade_gains(1, 2),
        ((3.0 * PI / 8.0).cos() as f32, (3.0 * PI / 8.0).sin() as f32)
    );
    assert_eq!(crossfade_gains(0, 0), quarter, "no samples counts as one");
}

/// A stereo block whose every frame differs: frame i = (l + i, r − i).
fn stereo(frames: usize, l: f32, r: f32) -> AudioFrame {
    AudioFrame {
        data: (0..frames)
            .flat_map(|i| [l + i as f32, r - i as f32])
            .collect(),
        channels: 2,
        sample_rate: 48_000,
        timecode_100ns: None,
    }
}

const FMT: AudioFormat = AudioFormat {
    frames: 3,
    channels: 2,
    sample_rate: 48_000,
};

#[test]
fn a_block_crossfades_every_sample_on_the_window_curve() {
    let from = stereo(3, 0.5, -0.5);
    let to = stereo(3, 0.25, 1.0);
    let out = mix_audio_block(Some(&from), Some(&to), 3, 9, FMT);
    assert_eq!((out.channels, out.sample_rate), (2, 48_000));
    assert_eq!(out.timecode_100ns, None);
    assert_eq!(out.data.len(), 6);
    for i in 0..3 {
        let (gf, gt) = crossfade_gains(3 + i as u64, 9);
        let fi = i as f32;
        assert_eq!(out.data[2 * i], gf * (0.5 + fi) + gt * (0.25 + fi), "L {i}");
        assert_eq!(
            out.data[2 * i + 1],
            gf * (-0.5 - fi) + gt * (1.0 - fi),
            "R {i}"
        );
    }
}

#[test]
fn a_mono_side_feeds_both_channels_and_a_missing_side_is_silence() {
    let mono = AudioFrame {
        data: vec![0.1, 0.2, 0.3],
        channels: 1,
        sample_rate: 48_000,
        timecode_100ns: None,
    };
    let out = mix_audio_block(Some(&mono), None, 0, 3, FMT);
    for i in 0..3 {
        let (gf, gt) = crossfade_gains(i as u64, 3);
        let want = gf * mono.data[i] + gt * 0.0;
        assert_eq!(
            (out.data[2 * i], out.data[2 * i + 1]),
            (want, want),
            "frame {i}"
        );
    }
    let to_only = mix_audio_block(None, Some(&mono), 0, 3, FMT);
    let (gf, gt) = crossfade_gains(2, 3);
    assert_eq!(to_only.data[4], gf * 0.0 + gt * 0.3);

    let silence = mix_audio_block(None, None, 0, 3, FMT);
    assert_eq!(silence.data, vec![0.0; 6]);

    let short = stereo(1, 0.5, 0.5);
    let out = mix_audio_block(Some(&short), None, 0, 3, FMT);
    assert_ne!(out.data[0], 0.0, "the frame it has");
    assert_eq!(&out.data[2..], &[0.0; 4], "frames past its end are silence");

    let no_channels = AudioFrame {
        data: vec![1.0; 6],
        channels: 0,
        sample_rate: 48_000,
        timecode_100ns: None,
    };
    assert_eq!(
        mix_audio_block(Some(&no_channels), None, 0, 3, FMT).data,
        vec![0.0; 6]
    );
}

#[test]
fn a_mix_job_names_its_weight_and_its_span_of_the_window() {
    let mix = MixJob {
        stamp_100ns: T0,
        from: None,
        to: None,
        slot: 4,
        n_slots: 9,
    };
    assert_eq!(mix.weight_q8(), 128);
    assert_eq!(mix.sample_span(1600), (6400, 14_400));
    let first = MixJob { slot: 0, ..mix };
    assert_eq!(first.weight_q8(), 14);
    assert_eq!(first.sample_span(3), (0, 27));
}

#[test]
fn an_active_window_reports_its_progress_in_percent() {
    let w = Window::new(
        Some(1),
        2,
        b(3),
        &TransitionSpec::fade(300, SpecSource::Setting),
    );
    assert_eq!(
        ActiveWindow::of(&w, Some(b(6))),
        ActiveWindow {
            from: Some(1),
            to: 2,
            start_boundary_100ns: b(3),
            n_slots: 9,
            served_slots: 4,
            progress: 44,
        }
    );
    assert_eq!(ActiveWindow::of(&w, None).progress, 0);
    assert_eq!(ActiveWindow::of(&w, Some(b(11))).progress, 100);
    let cut = Window::new(None, 2, b(3), &TransitionSpec::cut(SpecSource::Setting));
    assert_eq!(ActiveWindow::of(&cut, Some(b(9))).progress, 0);
}

#[test]
fn a_window_covers_its_slots_until_a_later_cut_truncates_it() {
    let mut w = Window::new(
        Some(1),
        2,
        b(3),
        &TransitionSpec::fade(300, SpecSource::Setting),
    );
    assert_eq!(w.covered(), 9);
    w.truncate(b(6));
    assert_eq!(w.covered(), 3);
    let cut = Window::new(Some(1), 2, b(3), &TransitionSpec::cut(SpecSource::Setting));
    assert_eq!(cut.covered(), 0);
}

#[test]
fn a_truncated_window_reports_its_progress_against_the_boundaries_it_covers() {
    let mut w = Window::new(
        Some(1),
        2,
        b(3),
        &TransitionSpec::fade(300, SpecSource::Setting),
    );
    w.truncate(b(6)); // a later cut: the window covers b(3)..=b(5)
    assert_eq!(ActiveWindow::of(&w, Some(b(4))).progress, 66, "2 of 3");
    let done = ActiveWindow::of(&w, Some(b(5)));
    assert_eq!(
        (done.n_slots, done.served_slots, done.progress),
        (9, 3, 100),
        "served to its end: 100 %, while the curve keeps its 9 slots"
    );
}

#[test]
fn a_fade_waits_for_its_cue_at_most_fifteen_boundaries_and_a_cut_never_waits() {
    assert_eq!(CUE_WAIT_MAX_SLOTS, 15, "CUE_WAIT_MAX = 500 ms at 30 fps");
    let w = Window::cued(
        Some(1),
        2,
        b(3),
        &TransitionSpec::fade(300, SpecSource::Setting),
    );
    assert_eq!(
        w.cue,
        Cue::Waiting {
            deadline_100ns: b(18)
        }
    );
    assert_eq!(
        (w.cut_100ns, w.start_100ns, w.n_slots, w.end_100ns),
        (b(3), b(3), 9, b(27)),
        "until the cue opens it may end as late as 15 + 9 slots after the cut"
    );
    assert!(!w.covers(b(2)), "before the cut");
    assert!(w.covers(b(3)) && w.covers(b(26)));
    assert!(!w.covers(b(27)), "the end is exclusive");
    assert_eq!(w.slot(b(3)), None, "nothing mixes while the cue waits");
    assert_eq!((w.covered(), w.served(Some(b(20)))), (9, 0));
    assert_eq!(ActiveWindow::of(&w, Some(b(20))).progress, 0);

    let cut = Window::cued(Some(1), 2, b(3), &TransitionSpec::cut(SpecSource::Setting));
    assert_eq!(
        (cut.cue, cut.cut_100ns, cut.end_100ns),
        (Cue::Open, b(3), b(3)),
        "a Cut is open at once and mixes nothing"
    );
}

/// #245: a fade INTO Blank opens at once (its black is the standby, always
/// ready): no cue wait, the mix over its 9 slots from the cut. A fade OUT
/// of Blank waits for the playlist's cue like any fade, and a cut into
/// Blank stays a zero-length window.
#[test]
fn a_fade_into_blank_never_waits_for_a_cue() {
    let blank = sp_core::config::PROGRAM_BLANK_ID;
    let fade = TransitionSpec::fade(300, SpecSource::Setting);
    let into = Window::cued(Some(1), blank, b(3), &fade);
    assert_eq!(
        (into.cue, into.start_100ns, into.end_100ns),
        (Cue::Open, b(3), b(12)),
        "open at once, the fade over b(3)..b(12)"
    );
    assert_eq!(into.slot(b(3)), Some(0), "the first boundary already mixes");
    let out_of = Window::cued(Some(blank), 2, b(3), &fade);
    assert_eq!(
        out_of.cue,
        Cue::Waiting {
            deadline_100ns: b(18)
        }
    );
    let cut = Window::cued(
        Some(1),
        blank,
        b(3),
        &TransitionSpec::cut(SpecSource::Setting),
    );
    assert_eq!((cut.cue, cut.end_100ns), (Cue::Open, b(3)));
}

#[test]
fn a_cue_opens_on_its_boundary_and_lays_the_fade_from_there() {
    let w = Window::cued(
        Some(1),
        2,
        b(3),
        &TransitionSpec::fade(300, SpecSource::Setting),
    );
    let mut opened = w;
    assert_eq!(opened.open(b(8)), 5, "it waited b(3)..=b(7)");
    assert_eq!(opened.cue, Cue::Open);
    assert_eq!(
        (opened.cut_100ns, opened.start_100ns, opened.end_100ns),
        (b(3), b(8), b(17))
    );
    assert!(opened.covers(b(3)), "the held boundaries stay the window's");
    assert!(opened.covers(b(16)) && !opened.covers(b(17)));
    assert_eq!(opened.slot(b(7)), None, "held, not mixed");
    assert_eq!(opened.slot(b(8)), Some(0));
    assert_eq!(opened.slot(b(16)), Some(8));
    assert_eq!(opened.slot(b(17)), None);
    assert_eq!(opened.covered(), 9);
    assert_eq!(opened.served(Some(b(7))), 0);
    assert_eq!(opened.served(Some(b(10))), 3);
    assert_eq!(
        ActiveWindow::of(&opened, Some(b(10))),
        ActiveWindow {
            from: Some(1),
            to: 2,
            start_boundary_100ns: b(8),
            n_slots: 9,
            served_slots: 3,
            progress: 33,
        }
    );

    let mut at_once = w;
    assert_eq!(at_once.open(b(3)), 0, "live on the cut boundary");
    assert_eq!((at_once.start_100ns, at_once.end_100ns), (b(3), b(12)));
    let mut timed_out = w;
    assert_eq!(timed_out.open(b(18)), 15, "the deadline");
    assert_eq!((timed_out.start_100ns, timed_out.end_100ns), (b(18), b(27)));
}

#[test]
fn a_later_cut_freezes_a_waiting_cue_but_only_truncates_an_open_one() {
    let w = Window::cued(
        Some(1),
        2,
        b(3),
        &TransitionSpec::fade(300, SpecSource::Setting),
    );
    let mut frozen = w;
    frozen.truncate(b(6));
    assert_eq!((frozen.cue, frozen.end_100ns), (Cue::Frozen, b(6)));
    assert!(frozen.covers(b(5)) && !frozen.covers(b(6)));
    assert_eq!(frozen.slot(b(4)), None, "it never mixes");
    assert_eq!(
        (frozen.covered(), frozen.served(Some(b(20)))),
        (0, 0),
        "a frozen cue covers no mixed boundary"
    );

    let mut open = w;
    open.open(b(4));
    open.truncate(b(8));
    assert_eq!((open.cue, open.end_100ns), (Cue::Open, b(8)));
    assert_eq!((open.covered(), open.served(Some(b(20)))), (4, 4));
}

#[test]
fn a_window_holds_its_outgoing_source_from_its_cut_to_its_end_while_its_cue_does_not_run() {
    // #215 review rounds 4 + 5: the ONE predicate behind `on_air` and the
    // freeze. The waiting fade: cut b(3), latest end b(3 + 15 + 9) = b(27).
    let waiting = Window::cued(
        Some(1),
        2,
        b(3),
        &TransitionSpec::fade(300, SpecSource::Setting),
    );
    assert!(!waiting.holds_on_air(b(2)), "a cut before it replaces it");
    assert!(waiting.holds_on_air(b(3)), "a same-slot re-cut");
    assert!(waiting.holds_on_air(b(27)), "a cut on its latest end");
    assert!(!waiting.holds_on_air(b(28)), "past its latest end");
    let mut open = waiting;
    open.open(b(4));
    assert!(
        !open.holds_on_air(b(5)),
        "an open fade mixes, it holds nothing"
    );

    let mut frozen = waiting;
    assert!(frozen.truncate(b(6)), "a cut inside its span freezes it");
    assert!(frozen.holds_on_air(b(6)), "frozen, ending on the boundary");
    assert!(!frozen.truncate(b(5)), "already frozen: only truncated");
    assert_eq!((frozen.cue, frozen.end_100ns), (Cue::Frozen, b(5)));

    let mut on_end = waiting;
    assert!(on_end.truncate(b(27)), "a cut on its latest end freezes it");
    assert_eq!(on_end.cue, Cue::Frozen);
    let mut late = waiting;
    assert!(
        !late.truncate(b(28)),
        "a cut after its latest end leaves it waiting"
    );
    assert_eq!((late.cue, late.end_100ns), (waiting.cue, b(27)));

    let mut running = open;
    assert!(!running.truncate(b(8)), "an open fade is only truncated");
    assert_eq!((running.cue, running.end_100ns), (Cue::Open, b(8)));
}
