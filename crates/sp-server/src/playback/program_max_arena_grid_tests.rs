use super::*;

const P: f64 = NOMINAL_PERIOD_NS;

fn at(t0: Instant, ns: f64) -> Instant {
    t0 + Duration::from_nanos(ns.round() as u64)
}

/// `line`'s phase against `t0`, −period/2 … period/2, ns.
fn phase(grid: &ArrivalGrid, t0: Instant, period: f64) -> f64 {
    let line = grid.grid().expect("a grid").line.at;
    fold((line - t0).as_nanos() as f64, period)
}

/// `n` arrivals from `from` on, `apart` apart.
fn feed(grid: &mut ArrivalGrid, t0: Instant, from: f64, n: usize, apart: f64) {
    for i in 0..n {
        grid.observe(at(t0, from + i as f64 * apart), Duration::ZERO);
    }
}

fn close(a: f64, b: f64, within: f64) {
    assert!((a - b).abs() <= within, "{a} is not {b} ± {within}");
}

#[test]
fn folding_takes_the_nearest() {
    close(fold(17.0, 5.0), 2.0, 1e-9);
    close(fold(18.0, 5.0), -2.0, 1e-9);
    close(fold(-17.0, 5.0), -2.0, 1e-9);
}

/// The likelihood at five phases, by a numpy model of the same formulas.
fn likely(filter: &PhaseFilter, is: [f64; 5]) {
    for (bin, is) in [0, 20, 60, 70, 159].into_iter().zip(is) {
        let had = filter.likely[bin];
        assert!(
            (had / is - 1.0).abs() < 1e-9,
            "bin {bin}: {had} is not {is}"
        );
    }
}

#[test]
fn the_likelihood_follows_its_formulas() {
    let mut filter = PhaseFilter::default();
    close(
        filter.picture(5.0 * MS, 8.0 * MS),
        0.18897788057961795,
        1e-12,
    );
    likely(&filter, ONE);
    let (phase, gathered) = filter.phase();
    close(phase, 6.5 * MS, 1e-3);
    close(gathered, 0.851_789_185_427_931, 1e-12);
    filter.elapse(66.0 * MS);
    likely(&filter, ELAPSED);
    // Four refreshes on, 1 ms narrower at its start, half at its end.
    let on = 4.0 * FRAME_NS;
    filter.picture(on + 6.0 * MS, on + 7.5 * MS);
    likely(&filter, TWO);
    close(filter.phase().0, 6_664_482.601_677_602, 1e-3);
    close(filter.phase().1, 0.956_937_832_704_314_4, 1e-12);
    // 4.5 pictures: the spread's cap.
    filter.elapse(148.5 * MS);
    likely(&filter, CAPPED);
    // 600 pictures: anything again.
    filter.elapse(19_800.0 * MS);
    likely(&filter, [1.0 / 160.0; 5]);
    assert!(filter.phase().1 < 1e-9);
}

const ONE: [f64; 5] = [
    0.0002992813012729642,
    0.0004045366756935909,
    0.030021712896997173,
    0.026045822434710535,
    0.00029896869235292384,
];
const ELAPSED: [f64; 5] = [
    0.00032310076347888986,
    0.0004289751511990052,
    0.029898759014294302,
    0.025932181233080973,
    0.00032278628569536855,
];
const TWO: [f64; 5] = [
    4.058107009760878e-06,
    5.8798566759944394e-06,
    0.047323683016006174,
    0.03744011619455368,
    4.0530607532622495e-06,
];
const CAPPED: [f64; 5] = [
    6.027210661498959e-05,
    6.211993978507741e-05,
    0.046675648767493395,
    0.037042063648920064,
    6.026700713971903e-05,
];
#[test]
fn the_slope_is_the_period_with_frames_left_out() {
    let samples: VecDeque<(i64, f64)> = [3, 5, 6, 11, 40]
        .into_iter()
        .map(|k| (k, 700.0 + k as f64 * 16.5))
        .collect();
    close(slope(&samples), 16.5, 1e-9);
    let samples: VecDeque<(i64, f64)> = [(0, 0.0), (1, 1.0), (2, 5.0)].into();
    close(slope(&samples), 2.5, 1e-9);
}

#[test]
fn sixteen_pictures_make_the_grid() {
    let t0 = Instant::now();
    let mut grid = ArrivalGrid::default();
    // The first of these narrow windows is expected nowhere, 15 more are:
    // 1 − (15/16)^15 = 0.62.
    feed(&mut grid, t0, 0.0, 15, 2.0 * P);
    assert_eq!(grid.grid(), None, "fifteen");
    feed(&mut grid, t0, 30.0 * P, 1, P);
    let made = grid.grid().expect("sixteen");
    // The middle of the narrowest window, 0.5 ms.
    close(phase(&grid, t0, P), -0.25 * MS, 0.05 * MS);
    assert_eq!(made.line.period, Duration::from_nanos(16_666_667));
    assert!(!grid.measured());
    // Its last picture + 10 s.
    let until = (made.until - t0).as_nanos() as f64;
    close(until, 30.0 * P + 10.0 * S, 2.0);
    assert_eq!(grid.steps(), 0);
}

#[test]
fn known_arrivals_count_once() {
    let t0 = Instant::now();
    let mut grid = ArrivalGrid::default();
    feed(&mut grid, t0, 0.0, 10, 2.0 * P);
    feed(&mut grid, t0, 0.0, 10, 2.0 * P);
    assert_eq!(grid.grid(), None);
    feed(&mut grid, t0, 0.0, 16, 2.0 * P);
    assert!(grid.grid().is_some());
}

/// Pictures at any phase make no grid.
#[test]
fn pictures_on_no_one_phase_make_no_grid() {
    let t0 = Instant::now();
    // Many phases, and two in turn (Arena at 24 Hz).
    for apart in [2.37, 2.5] {
        let mut grid = ArrivalGrid::default();
        for n in 0..300 {
            let found = at(t0, f64::from(n) * apart * P);
            grid.observe(found, Duration::from_micros(2_100));
            assert_eq!(grid.grid(), None, "{apart}, picture {n}");
        }
    }
}

/// One picture 7 ms late moves the grid by nothing; a step wins within 0.5 s
/// and counts once.
#[test]
fn a_late_picture_moves_nothing_a_step_wins() {
    let t0 = Instant::now();
    let mut grid = ArrivalGrid::default();
    feed(&mut grid, t0, 0.0, 60, 2.0 * P);
    let before = phase(&grid, t0, P);
    grid.observe(at(t0, 120.0 * P + 7.0 * MS), Duration::ZERO);
    close(phase(&grid, t0, P), before, 0.1 * MS);
    feed(&mut grid, t0, 122.0 * P, 60, 2.0 * P);
    assert_eq!(grid.steps(), 0);
    feed(&mut grid, t0, 242.0 * P + 5.0 * MS, 15, 2.0 * P);
    close(phase(&grid, t0, P), 4.75 * MS, 0.2 * MS);
    assert_eq!(grid.steps(), 1);
    feed(&mut grid, t0, 272.0 * P + 1.0 * MS, 15, 2.0 * P);
    close(phase(&grid, t0, P), 0.75 * MS, 0.2 * MS);
    assert_eq!(grid.steps(), 2);
    // 3 ms are followed in several moves of up to 1.8 ms: no step.
    feed(&mut grid, t0, 302.0 * P + 4.0 * MS, 30, 2.0 * P);
    close(phase(&grid, t0, P), 3.75 * MS, 0.2 * MS);
    assert_eq!(grid.steps(), 2);
}

/// A window of half a refresh says nothing; one of 8 ms still counts.
#[test]
fn a_window_too_long_is_left_out() {
    let t0 = Instant::now();
    let told = |late: u64| {
        let mut grid = ArrivalGrid::default();
        for i in 0..100 {
            let found = at(t0, f64::from(i) * 2.0 * P);
            grid.observe(found, Duration::from_micros(late));
        }
        grid
    };
    assert_eq!(told(8_001).grid(), None);
    close(phase(&told(8_000), t0, P), -4.0 * MS, 0.3 * MS);
}

/// The engine's pause: a wide window with the grid in it leaves the grid
/// there; the narrow ones before it are not outvoted.
#[test]
fn in_the_pause_the_grid_stays() {
    let t0 = Instant::now();
    let mut grid = ArrivalGrid::default();
    feed(&mut grid, t0, 0.0, 60, 2.0 * P);
    let before = phase(&grid, t0, P);
    // Told 2 ms late, 6 ms wide, for three seconds.
    for i in 60..150 {
        let found = at(t0, f64::from(i) * 2.0 * P + 2.0 * MS);
        grid.observe(found, Duration::from_millis(6));
    }
    close(phase(&grid, t0, P), before, 0.7 * MS);
    assert_eq!(grid.steps(), 0);
}

/// Arena's own rate, from thirty seconds on; the grid runs on as long before
/// and after.
#[test]
fn the_period_is_measured_and_the_grid_holds_eight_seconds() {
    let t0 = Instant::now();
    let arena = S / 59.993;
    let holds = |grid: &ArrivalGrid, last: usize| {
        let until = grid.grid().expect("a grid").until - t0;
        until.as_nanos() as f64 - last as f64 * 2.0 * arena
    };
    let mut grid = ArrivalGrid::default();
    // The first line at picture 15, one each 0.5 s (15 pictures: 0.50006 s)
    // from there: the 61st at picture 915, 30.003 s on.
    feed(&mut grid, t0, 0.0, 915, 2.0 * arena);
    assert!(!grid.measured());
    assert_eq!(grid.period(), Duration::from_nanos(16_666_667));
    close(holds(&grid, 914), 8.0 * S, 2.0);
    feed(&mut grid, t0, 915.0 * 2.0 * arena, 1, arena);
    assert!(grid.measured());
    close(grid.period().as_nanos() as f64, arena, 5.0);
    close(holds(&grid, 915), 8.0 * S, 2.0);
    assert_eq!(grid.steps(), 0);
}

/// Only the last two minutes count.
#[test]
fn the_fit_covers_the_last_two_minutes() {
    let t0 = Instant::now();
    let mut grid = ArrivalGrid::default();
    let (a, b) = (2.0 * P, 2.0 * P * 1.000_02);
    feed(&mut grid, t0, 0.0, 1300, a);
    feed(&mut grid, t0, 1299.0 * a + b, 3900, b);
    close(grid.period().as_nanos() as f64, b / 2.0, 5.0);
    let newest = grid.samples.back().unwrap().1;
    let oldest = grid.samples.front().unwrap().1;
    close(newest - oldest, 119.75 * S, 0.25 * S);
    close(grid.samples.len() as f64, 240.0, 1.0);
}

/// A step inside the first fit tilts the period; the grid is given up before
/// the tilt takes the sends near Arena's read. They lie 5.7 ms before it and
/// must stay 3.5 ms away: 2.2 ms.
#[test]
fn an_early_step_never_carries_the_held_grid_out_of_the_margin() {
    let arena = S / 59.993;
    let every = 2.0 * arena;
    for step in [-5.0 * MS, -3.0 * MS, 3.0 * MS, 5.0 * MS] {
        for at_s in [4.0, 10.0, 16.0, 22.0] {
            let t0 = Instant::now();
            let mut grid = ArrivalGrid::default();
            let before = (at_s * S / every) as usize;
            let all = (31.5 * S / every) as usize;
            feed(&mut grid, t0, 0.0, before, every);
            let from = before as f64 * every + step;
            feed(&mut grid, t0, from, all - before, every);
            assert!(grid.measured());
            let held = grid.grid().unwrap();
            let period = held.line.period.as_nanos() as f64;
            let line = (held.line.at - t0).as_nanos() as f64;
            let until = (held.until - t0).as_nanos() as f64;
            let last = line + ((until - line) / period).floor() * period;
            // `feed` tells each picture 0.5 ms wide: it lies at the middle.
            let off = fold(last - (from - 0.25 * MS), arena);
            assert!(off.abs() < 2.2 * MS, "{step} at {at_s} s: {off}");
        }
    }
}

/// A grid that ran out starts anew wherever the pictures lie: no step, and
/// the measured period stays.
#[test]
fn a_grid_that_ran_out_starts_again_with_its_period() {
    let t0 = Instant::now();
    let arena = S / 59.993;
    let mut grid = ArrivalGrid::default();
    feed(&mut grid, t0, 0.0, 1300, 2.0 * arena);
    let last = 1299.0 * 2.0 * arena;
    // Eight seconds to the nanosecond: still the same grid.
    grid.observe(
        at(t0, last) + Duration::from_secs(8),
        Duration::from_millis(9),
    );
    assert!(grid.grid().is_some());
    let from = last + 9.0 * S;
    feed(&mut grid, t0, from, 15, 2.0 * arena);
    assert_eq!(grid.grid(), None, "fifteen pictures");
    feed(&mut grid, t0, from + 30.0 * arena, 1, arena);
    let again = grid.grid().expect("sixteen");
    let line = (again.line.at - t0).as_nanos() as f64;
    close(fold(line - from, arena), -0.25 * MS, 0.05 * MS);
    assert_eq!(grid.steps(), 0);
    assert!(grid.measured());
    close(again.line.period.as_nanos() as f64, arena, 5.0);
    assert_eq!(grid.samples.len(), 1);
}

/// Where the `windows` say a grid line lies, made afterwards: the phase with
/// the least summed distance to them (each at most 3 ms).
fn best(windows: &[(f64, f64)], period: f64) -> f64 {
    let far = |phase: f64| -> f64 {
        let out = |w: &(f64, f64)| {
            let half = (w.1 - w.0) / 2.0;
            let off = fold(phase - (w.0 + w.1) / 2.0, period).abs();
            (off - half).clamp(0.0, 3.0 * MS)
        };
        windows.iter().map(out).sum()
    };
    let phases = (0..334).map(|i| f64::from(i) * 0.05 * MS);
    let all: Vec<(f64, f64)> = phases.map(|phase| (phase, far(phase))).collect();
    let least = all.iter().map(|a| a.1).fold(f64::MAX, f64::min);
    let at: Vec<f64> = all
        .iter()
        .filter(|a| a.1 <= least + 1.0)
        .map(|a| a.0)
        .collect();
    let around = |phase: &f64| fold(phase - at[0], period);
    at[0] + at.iter().map(around).sum::<f64>() / at.len() as f64
}

/// Arena's arrivals as wall-bridge's engine 0.2.34 told them on resolume-snv
/// (22.12.2026): "µs since the one before, `late_max_us`" each.
pub(in super::super) fn recorded() -> Vec<(f64, f64)> {
    let mut t = 0.0;
    include_str!("testdata/arena_arrivals_0234.txt")
        .split_whitespace()
        .map(|entry| {
            let (gap, late) = entry.split_once(',').expect("two numbers");
            t += gap.parse::<f64>().unwrap() * 1e3;
            (t, late.parse::<f64>().unwrap() * 1e3)
        })
        .collect()
}

/// The recording as the box would have read it, once a second, against the
/// best estimate made afterwards: the windows of 1.5 s to each side.
#[test]
fn on_the_recording_the_grid_stays_near_arenas_pictures() {
    let t0 = Instant::now();
    let arrivals = recorded();
    let arena = S / 59.993;
    let end = arrivals.last().unwrap().0;
    let mut grid = ArrivalGrid::default();
    let mut errors = Vec::new();
    let mut display = Vec::new();
    let mut told = arrivals.iter().peekable();
    for half in 10..((end / S) as u64 - 2) * 2 {
        let now = half as f64 * S / 2.0;
        if half % 2 == 0 {
            while let Some((t, late)) = told.next_if(|a| a.0 <= now) {
                let late = Duration::from_nanos(*late as u64);
                grid.observe(at(t0, *t), late);
            }
        }
        let near = arrivals.iter().filter(|a| (a.0 - now).abs() < 1.5 * S);
        let windows: Vec<(f64, f64)> = near.map(|a| (a.0 - a.1, a.0)).collect();
        let best = best(&windows, arena);
        let used = grid.grid().expect("a grid after 5 s");
        assert!(at(t0, now) <= used.until, "it never runs out");
        let line = (used.line.at - t0).as_nanos() as f64;
        let period = used.line.period.as_nanos() as f64;
        let line = line + ((now - line) / period).round() * period;
        errors.push(fold(line - best, arena).abs());
        display.push(fold(best, S / 60.0005).abs());
    }
    let share = |of: &[f64], ms: f64| {
        let over = of.iter().filter(|e| **e > ms * MS).count();
        over as f64 / of.len() as f64
    };
    // The room is ~4 ms to each side of the quiet middle.
    errors.sort_by(f64::total_cmp);
    let typical = errors[errors.len() / 2];
    assert!(typical < 0.6 * MS, "{typical} ns");
    assert!(share(&errors, 1.5) < 0.10, "{}", share(&errors, 1.5));
    assert!(share(&errors, 4.0) < 0.02, "{}", share(&errors, 4.0));
    // Against the display's refresh Arena's pictures come anywhere.
    assert!(share(&display, 4.0) > 0.2, "{}", share(&display, 4.0));
}
