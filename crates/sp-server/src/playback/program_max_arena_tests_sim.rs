//! #272: Arena's clock slides through the display's refresh, and the sends
//! stay clear of its read of the texture: ten minutes (4.5 passes) of the
//! measured clocks through the real pacer and the real choice of grid.

use std::time::{Duration, Instant};

use sp_gpu::VblankGrid;

use super::{ArenaClock, Arrival, Engine, GridSource};
use crate::playback::program_max_vblank::VblankPacer;

const MS: f64 = 1e6;
const S: f64 = 1e9;
/// Measured on resolume-snv, 22.12.2026.
const ARENA: f64 = S / 59.993;
const DISPLAY: f64 = S / 60.0005;
/// The wall's own, behind the bridge (the LED processor's timing).
const WALL: f64 = S / 59.979;
const OFFER: f64 = S / 30.0;
/// Arena's jitter: a normal one of this σ has its p99 at 2.3 ms.
const JITTER: f64 = 0.9 * MS;
/// Arena reads the texture this long before its picture arrives.
const READ_BEFORE_ARRIVAL: f64 = 4.2 * MS;
/// The engine looks at Arena's texture this often, but not in the pause
/// before the wall's vblank.
const LOOK: f64 = 2.15 * MS;
const PAUSE: f64 = 3.5 * MS;
/// The box's settings.
const SEND_PHASE: Duration = Duration::from_millis(19);
const COMPOSE_PHASE: Duration = Duration::from_millis(13);
/// The least distance a send may have from Arena's read. The wall juddered
/// for up to ~20 s around the meeting point, 1.2 ms to each side.
const CLEAR: f64 = 3.0 * MS;
/// A step of Arena's clock is followed within this.
const STEP_FOLLOWED: f64 = 2.0 * S;

fn fold(x: f64, period: f64) -> f64 {
    x - (x / period).round() * period
}

/// A splitmix64 stream: the same run every time.
struct Noise(u64);

impl Noise {
    fn unit(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        (z ^ (z >> 31)) as f64 / u64::MAX as f64
    }

    /// Normal, by twelve uniforms.
    fn normal(&mut self) -> f64 {
        (0..12).map(|_| self.unit()).sum::<f64>() - 6.0
    }
}

/// What happens to Arena and the engine; seconds.
#[derive(Default)]
struct Script {
    /// (at, ms): Arena's clock jumps.
    steps: Vec<(f64, f64)>,
    /// The picture stands still.
    still: Vec<(f64, f64)>,
    /// No engine answers, and it forgets what it had.
    gone: Vec<(f64, f64)>,
}

fn within(spans: &[(f64, f64)], t: f64) -> bool {
    spans.iter().any(|(a, b)| t >= a * S && t < b * S)
}

impl Script {
    /// Arena's phase shift at `t`.
    fn shift(&self, t: f64) -> f64 {
        let before = self.steps.iter().filter(|(at, _)| at * S <= t);
        before.map(|(_, ms)| ms * MS).sum()
    }

    fn just_stepped(&self, t: f64) -> bool {
        self.steps
            .iter()
            .any(|(at, _)| t >= at * S && t < at * S + STEP_FOLLOWED)
    }
}

/// One boundary as sent.
struct Sent {
    t: f64,
    /// From Arena's read, the shorter way round.
    from_read: f64,
    since_last: f64,
    repicked: bool,
    lead: f64,
    source: Option<GridSource>,
}

struct Run {
    sent: Vec<Sent>,
    clock: ArenaClock,
    end: Instant,
}

fn run(script: &Script, seconds: f64, display_only: bool) -> Run {
    let start = Instant::now() + Duration::from_secs(3600);
    let at = |t: f64| start + Duration::from_nanos(t.round() as u64);
    let mut noise = Noise(272);
    let clock = ArenaClock::default();
    let mut pacer = VblankPacer::default();
    let display = VblankGrid {
        at: at(5.0 * MS),
        period: Duration::from_nanos(DISPLAY.round() as u64),
    };
    let (mut frame, mut asked) = (0u64, 0.0);
    let mut fresh: Vec<Arrival> = Vec::new();
    let mut last = None;
    let mut sent = Vec::new();
    let offers = (seconds * 30.0) as u64;
    for i in 0..offers {
        let t = i as f64 * OFFER;
        // Arena's pictures until now, one every second frame.
        loop {
            let nominal = frame as f64 * 2.0 * ARENA;
            let arrival = nominal + script.shift(nominal) + 7.0 * MS + noise.normal() * JITTER;
            if arrival > t {
                break;
            }
            frame += 1;
            // The first look after it, and the last one before.
            let past = arrival.rem_euclid(WALL);
            let looks = (past / LOOK).ceil() * LOOK;
            let (found, late) = if looks > WALL - PAUSE {
                let last = ((WALL - PAUSE) / LOOK).floor() * LOOK;
                (arrival - past + WALL, WALL - last)
            } else {
                (arrival - past + looks, LOOK)
            };
            let seen = !within(&script.still, arrival) && !within(&script.gone, arrival);
            if arrival >= 0.0 && seen {
                fresh.push(Arrival {
                    at: at(found),
                    late: Duration::from_nanos(late as u64),
                });
            }
        }
        if t - asked >= S {
            asked = t;
            if within(&script.gone, t) {
                fresh.clear();
                clock.silent(Engine::Unreachable);
            } else {
                clock.heard(&std::mem::take(&mut fresh));
            }
        }
        let now = at(t);
        let chosen = clock.choose(Some(display), now);
        let grid = if display_only { Some(display) } else { chosen };
        let due = pacer.due(now, grid, SEND_PHASE, COMPOSE_PHASE);
        clock.sent(due.at);
        let send = (due.at - start).as_nanos() as f64;
        let read = 7.0 * MS + script.shift(send) - READ_BEFORE_ARRIVAL;
        sent.push(Sent {
            t,
            from_read: fold(send - read, ARENA).abs(),
            since_last: last.map_or(OFFER, |last| send - last),
            repicked: due.repicked,
            lead: send - t,
            source: clock.shared().used,
        });
        last = Some(send);
    }
    Run {
        sent,
        clock,
        end: at(seconds * S),
    }
}

impl Run {
    fn least(&self, judged: impl Fn(&Sent) -> bool) -> f64 {
        let judged = self.sent.iter().filter(|s| judged(s));
        judged.map(|s| s.from_read).fold(f64::MAX, f64::min)
    }

    /// The largest change of the time between two sends, re-picks and the
    /// boundaries `except` left out.
    fn unevenness(&self, except: impl Fn(&Sent) -> bool) -> f64 {
        self.sent
            .iter()
            .filter(|s| !s.repicked && !except(s))
            .map(|s| (s.since_last - 2.0 * ARENA).abs())
            .fold(0.0, f64::max)
    }

    fn repicks(&self) -> usize {
        self.sent.iter().filter(|s| s.repicked).count()
    }
}

/// The old pacing's fault, kept as the premise: on the display's grid the
/// sends run through Arena's read on every pass.
#[test]
fn on_the_displays_grid_the_sends_meet_arenas_read_on_every_pass() {
    let old = run(&Script::default(), 600.0, true);
    for pass in 0..4 {
        let from = f64::from(pass) * 133.4 * S;
        let least = old.least(|s| s.t >= from && s.t < from + 133.4 * S);
        assert!(least < 0.1 * MS, "pass {pass}: {least} ns");
    }
}

#[test]
fn the_sends_stay_clear_of_arenas_read_over_every_pass() {
    let new = run(&Script::default(), 600.0, false);
    // The first grid takes ~0.5 s of pictures and a poll: under 3 s.
    let settled = |s: &Sent| s.t >= 3.0 * S;
    let least = new.least(settled);
    assert!(least >= CLEAR, "{least} ns from Arena's read");
    assert!(
        new.sent
            .iter()
            .filter(|s| settled(s))
            .all(|s| s.source == Some(GridSource::Arena))
    );
    // Evenly: the grid is told once a second and moves the sends by less
    // than 1 ms then, under half of Arena's own jitter.
    let uneven = new.unevenness(|s| !settled(s));
    assert!(uneven < 1.0 * MS, "{uneven} ns");
    // One slot more or less per pass of the 30 fps clock (143 s).
    let repicks = new.repicks();
    assert!((3..=5).contains(&repicks), "{repicks} re-picks");
    // Never two boundaries waiting: the lead stays under one and a half.
    assert!(new.sent.iter().all(|s| s.lead < 1.5 * OFFER));
    assert!(new.sent.iter().all(|s| s.since_last > 0.4 * OFFER));

    let status = new.clock.status(new.end);
    assert_eq!((status.grid, status.source_changes), ("arena", 1));
    assert_eq!(status.steps, 0);
    let period = status.period_ns as f64;
    assert!((period - ARENA).abs() < 500.0, "{period} ns: 30 ppm");
    // 12.2 ms offset − (19 ms − a period) phase = 9.87 ms.
    let middle = status.send_to_arrival_us_p50;
    assert!((9_400..10_400).contains(&middle), "{middle} µs");
}

#[test]
fn a_step_of_arenas_clock_is_followed_within_two_seconds() {
    let script = Script {
        steps: vec![(100.3, 5.0), (160.7, -4.0), (230.1, 7.0), (300.9, 3.0)],
        ..Script::default()
    };
    let new = run(&script, 420.0, false);
    let least = new.least(|s| s.t >= 3.0 * S && !script.just_stepped(s.t + s.lead));
    assert!(least >= CLEAR, "{least} ns from Arena's read");
    let status = new.clock.status(new.end);
    // The 3 ms one is followed in two moves under 2 ms: not counted.
    assert_eq!((status.steps, status.source_changes), (3, 1));
    assert!(new.sent.iter().all(|s| s.lead < 1.5 * OFFER));
}

#[test]
fn a_still_picture_and_a_restarted_engine_keep_the_grid_for_its_bound() {
    let script = Script {
        // 25 s runs on; 80 s runs out.
        still: vec![(100.0, 125.0), (200.0, 280.0)],
        gone: vec![(330.0, 335.0), (400.0, 480.0)],
        ..Script::default()
    };
    let new = run(&script, 540.0, false);
    let sources = |from: f64, to: f64| {
        let mut seen: Vec<_> = new
            .sent
            .iter()
            .filter(|s| s.t >= from * S && s.t < to * S)
            .filter_map(|s| s.source.map(GridSource::as_str))
            .collect();
        seen.dedup();
        seen
    };
    assert_eq!(sources(3.0, 200.0), ["arena"], "25 s still: runs on");
    assert_eq!(sources(200.0, 285.0), ["arena", "display", "arena"]);
    assert_eq!(sources(285.0, 400.0), ["arena"], "5 s without an engine");
    assert_eq!(sources(400.0, 540.0), ["arena", "display", "arena"]);
    assert_eq!(new.clock.status(new.end).source_changes, 5);
    // Wherever Arena's grid is used, running on included.
    let least = new.least(|s| s.source == Some(GridSource::Arena));
    assert!(least >= CLEAR, "{least} ns from Arena's read");
    // A change of the source moves a send by half a refresh at most.
    let uneven = new.unevenness(|_| false);
    assert!(uneven <= ARENA / 2.0 + 0.1 * MS, "{uneven} ns");
    assert!(new.sent.iter().all(|s| s.lead < 1.5 * OFFER));
}

/// Two minutes of the box's own Arena, its steps and the engine's pause
/// among them, through the pacer: Arena's grid all the time, no boundary
/// dropped or doubled, and no slot picked again and again.
#[test]
fn on_the_recording_the_sends_stay_even() {
    let start = Instant::now();
    let at = |t: f64| start + Duration::from_nanos(t.round() as u64);
    let clock = ArenaClock::default();
    let mut pacer = VblankPacer::default();
    let arrivals: Vec<Arrival> = super::grid::tests::recorded()
        .into_iter()
        .map(|(t, late)| Arrival {
            at: at(t),
            late: Duration::from_nanos(late as u64),
        })
        .collect();
    let (mut told, mut repicks, mut last) = (0, 0, None::<Instant>);
    for i in 0..3_540u32 {
        let now = at(f64::from(i) * OFFER);
        if i % 30 == 0 {
            let known = arrivals.partition_point(|a| a.at <= now);
            clock.heard(&arrivals[told..known]);
            told = known;
        }
        let grid = clock.choose(None, now);
        let due = pacer.due(now, grid, SEND_PHASE, COMPOSE_PHASE);
        repicks += u32::from(due.repicked);
        assert!((due.at - now).as_nanos() as f64 <= 1.5 * OFFER);
        if i > 60 {
            assert_eq!(clock.shared().used, Some(GridSource::Arena));
            let since = last.map_or(OFFER, |last| (due.at - last).as_nanos() as f64);
            assert!((0.4 * OFFER..1.6 * OFFER).contains(&since), "{since} ns");
        }
        last = Some(due.at);
    }
    assert!(repicks <= 4, "{repicks} re-picks");
}
