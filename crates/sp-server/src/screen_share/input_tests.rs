//! #360: the share input over a REAL `ProgramBus` with `-3` on program, the
//! decode step over a fake decoder (`decode_tests::Fake`: a unit
//! `[w, h, fill]` is a `w × h` picture of `fill`). The standby black is 2×4,
//! so a job's size names whether it carried a picture.

use std::sync::Arc;
use std::time::Duration;

use sp_core::config::PROGRAM_SHARE_ID;
use sp_core::genlock::{GENLOCK_GRID_FPS, floor_boundary_100ns, strict_next_boundary_100ns};
use sp_core::screen_share::{STATE_BUFFERING, STATE_IDLE, STATE_PLAYING};
use sp_decoder::h264::H264Decoder;

use super::{ShareInput, run_share_loop};
use crate::playback::program_bus::{ProgramBus, ProgramJob, Take};
use crate::playback::submit_handoff::SubmitJob;
use crate::playback::vban_out::VbanClock;
use crate::screen_share::ShareShared;
use crate::screen_share::decode::tests::Fake;
use crate::screen_share::decode::{Decode, MakeDecoder};
use crate::screen_share::tests::{hello, logged};
use crate::screen_share::video::AccessUnit;

#[path = "input_tests_regrid.rs"]
mod regrid;

const T0: i64 = 17_900_000_000_000_000;

fn b(k: usize) -> i64 {
    let mut x = floor_boundary_100ns(T0, GENLOCK_GRID_FPS);
    for _ in 0..k {
        x = strict_next_boundary_100ns(x, GENLOCK_GRID_FPS);
    }
    x
}

fn drain(bus: &ProgramBus) -> Vec<SubmitJob> {
    let mut out = Vec::new();
    for _ in 0..64 {
        match bus.take_timeout(Duration::ZERO) {
            Take::Job(ProgramJob::Source(job), _) => out.push(job),
            Take::Job(ProgramJob::Standby { stamp_100ns }, _) => {
                panic!("the program filled {stamp_100ns}: the share must own it")
            }
            Take::Job(ProgramJob::Mix(_), _) => panic!("no mix on a cut"),
            Take::Idle | Take::Stopped => break,
        }
    }
    out
}

struct Rig {
    bus: Arc<ProgramBus>,
    shared: Arc<ShareShared>,
    input: ShareInput,
}

fn rig(on_program: bool) -> Rig {
    let bus = Arc::new(ProgramBus::new());
    if on_program {
        bus.select_initial(PROGRAM_SHARE_ID, None);
    }
    let shared = bus.share().clone();
    let input = ShareInput::new(shared.clone(), 2, 4);
    Rig { bus, shared, input }
}

impl Rig {
    fn run(&mut self, from: usize, to: usize) -> Vec<SubmitJob> {
        let mut jobs = Vec::new();
        for k in from..=to {
            self.input.service(b(k), &self.bus);
            jobs.extend(drain(&self.bus));
        }
        jobs
    }

    /// Decode every queued unit (the decode thread's work, inline).
    fn decode_all(&self) {
        let make: Box<MakeDecoder> = Box::new(|| Ok(Box::new(Fake) as Box<dyn H264Decoder>));
        let mut d = Decode::new(&self.shared, &*make);
        while d.step(Duration::from_millis(1)) {}
    }
}

fn unit(key: bool, ts_us: i64, fill: u8) -> AccessUnit {
    AccessUnit {
        key,
        ts_us,
        data: vec![4, 2, fill],
    }
}

#[test]
fn nobody_shares_the_input_owns_its_boundaries_with_standby() {
    let mut r = rig(true);
    let jobs = r.run(1, 3);
    assert_eq!(jobs.len(), 3);
    for (k, j) in jobs.iter().enumerate() {
        assert_eq!((j.width, j.height), (2, 4));
        assert!(!j.live);
        assert_eq!(j.video_tc_100ns, b(k + 1));
        assert_eq!(j.audio_tc_100ns, b(k + 1));
        assert_eq!(j.audio[0].data.len(), 3_200);
        assert!(j.audio[0].data.iter().all(|&x| x == 0.0));
        assert_eq!(j.audio[0].sample_rate, 48_000);
        assert_eq!(j.audio[0].channels, 2);
    }
    let st = r.shared.status();
    assert_eq!(st.state, STATE_IDLE);
    assert_eq!(st.boundaries, 3);
    // Connected, but not on the input before its next boundary.
    r.shared.claim(&hello("NB", Some(48_000))).unwrap();
    assert_eq!(r.shared.status().state, STATE_IDLE);
}

#[test]
fn off_program_nothing_is_offered_but_the_share_plays_on() {
    let mut r = rig(false);
    let g = r.shared.claim(&hello("NB", Some(48_000))).unwrap();
    for k in 0..60 {
        r.shared.push_audio(g, k * 10_000, &vec![0.25; 960]);
    }
    assert!(r.run(1, 4).is_empty());
    assert!(
        r.shared.playout().frames() < 28_800,
        "the stage took blocks"
    );
    assert_eq!(r.shared.status().state, STATE_PLAYING);
}

#[test]
fn a_share_with_sound_shows_the_picture_captured_with_the_sound_leaving() {
    let mut r = rig(true);
    let g = r.shared.claim(&hello("NB", Some(48_000))).unwrap();
    // 0.4 s of sound (the target: nothing over it is dropped) captured from
    // t = 0, 10 ms chunks.
    for k in 0..40 {
        r.shared.push_audio(g, k * 10_000, &vec![0.25; 960]);
    }
    // Pictures every 33.3 ms from t = 0, each `fill` = its index.
    for k in 0..12u8 {
        let ts = i64::from(k) * 33_333;
        // Captured at 0 = 0.2 s before b(1): not due by arrival yet.
        r.shared
            .push_video(g, unit(k == 0, ts, k), b(1) / 10 - 200_000 + ts);
    }
    r.decode_all();
    // b(1): the first block is made (held); silence and standby leave.
    let first = r.run(1, 1);
    assert_eq!(r.shared.status().state, STATE_PLAYING);
    assert_eq!((first[0].width, first[0].height), (2, 4));
    assert!(!first[0].live);
    // b(2): the block captured from t = 0 leaves: the picture of t = 0.
    let second = r.run(2, 2);
    assert_eq!((second[0].width, second[0].height), (4, 2));
    assert!(second[0].live);
    assert_eq!(second[0].video.expect_cpu()[0], 0);
    assert!(
        second[0].audio[0].data[3_000..]
            .iter()
            .all(|&x| (x - 0.25).abs() < 0.01)
    );
    // Later boundaries move on with the sound, one picture a block, 2.7 ms
    // behind it (the converter's delay: b(4)'s sound starts at 64.0 ms, the
    // picture of 33.3 ms).
    r.decode_all();
    let later = r.run(3, 5);
    let fills: Vec<u8> = later.iter().map(|j| j.video.expect_cpu()[0]).collect();
    assert_eq!(fills, vec![0, 1, 2]);
    assert_eq!(
        r.shared.status().shown,
        3,
        "a new picture each of b(2), b(4), b(5)"
    );
}

#[test]
fn a_share_without_sound_places_pictures_by_their_arrival() {
    let mut r = rig(true);
    let g = r.shared.claim(&hello("window", None)).unwrap();
    let now_us = b(1) / 10;
    // Captured at 1 s, arrived 0.5 s before now: with the 0.4 s target the
    // capture time due now is 1.1 s, so it shows.
    r.shared
        .push_video(g, unit(true, 1_000_000, 9), now_us - 500_000);
    r.decode_all();
    let jobs = r.run(1, 1);
    assert_eq!((jobs[0].width, jobs[0].height), (4, 2));
    assert!(jobs[0].live);
    assert!(jobs[0].audio[0].data.iter().all(|&x| x == 0.0));
}

#[test]
fn a_picture_not_due_yet_waits_and_the_last_one_is_held() {
    let mut r = rig(true);
    let g = r.shared.claim(&hello("window", None)).unwrap();
    let now_us = b(1) / 10;
    // Offset 0: a picture captured at `now` is due 0.4 s later.
    r.shared
        .push_video(g, unit(true, now_us - 400_000, 1), now_us - 400_000);
    r.shared
        .push_video(g, unit(false, now_us + 10_000_000, 2), now_us + 10_000_000);
    r.decode_all();
    let jobs = r.run(1, 3);
    let fills: Vec<u8> = jobs.iter().map(|j| j.video.expect_cpu()[0]).collect();
    assert_eq!(fills, vec![1, 1, 1]);
}

#[test]
fn a_session_that_ends_goes_back_to_standby() {
    let mut r = rig(true);
    let g = r.shared.claim(&hello("window", None)).unwrap();
    let now_us = b(1) / 10;
    r.shared
        .push_video(g, unit(true, now_us - 400_000, 5), now_us - 400_000);
    r.decode_all();
    assert_eq!(r.run(1, 1)[0].width, 4);
    r.shared.release(g);
    let jobs = r.run(2, 2);
    assert_eq!((jobs[0].width, jobs[0].height), (2, 4));
    assert!(!jobs[0].live);
    assert_eq!(r.shared.status().state, STATE_IDLE);
}

#[test]
fn a_session_with_sound_buffers_before_it_plays() {
    let mut r = rig(true);
    let g = r.shared.claim(&hello("NB", Some(48_000))).unwrap();
    r.shared.push_audio(g, 0, &vec![0.25; 960]);
    let jobs = r.run(1, 2);
    assert!(jobs.iter().all(|j| !j.live && j.width == 2));
    let st = r.shared.status();
    assert_eq!(st.state, STATE_BUFFERING);
    assert_eq!(st.target_ms, 400.0);
}

/// #360: a share whose socket came through the Cloudflare tunnel starts at
/// the deepest target and says so; one on the LAN stays at 400 ms (above).
#[test]
fn a_session_through_the_tunnel_starts_at_the_deepest_target() {
    let mut r = rig(true);
    let g = r
        .shared
        .claim_on(
            &hello("NB", Some(48_000)),
            crate::screen_share::audio_stage::SharePath::Tunnel,
        )
        .unwrap();
    r.shared.push_audio(g, 0, &vec![0.25; 960]);
    r.run(1, 2);
    let st = r.shared.status();
    assert_eq!(st.state, STATE_BUFFERING);
    assert_eq!(st.target_ms, 1500.0);
    assert!(st.tunnel, "the status names the tunnel");
    r.shared.release(g);
    let g = r.shared.claim(&hello("NB", Some(48_000))).unwrap();
    r.shared.push_audio(g, 0, &vec![0.25; 960]);
    r.run(3, 4);
    let st = r.shared.status();
    assert_eq!(st.target_ms, 400.0);
    assert!(!st.tunnel);
}

/// #360 review: a share with no sound through the tunnel places its
/// pictures by their arrival at the tunnel's delay, like its sound would be:
/// a picture that arrived 0.5 s ago (shown on the LAN, above) waits, one that
/// arrived 1.6 s ago shows.
#[test]
fn a_share_without_sound_through_the_tunnel_places_pictures_at_the_tunnels_delay() {
    use crate::screen_share::audio_stage::SharePath;
    for (arrived_ago_us, shows) in [(500_000, false), (1_600_000, true)] {
        let mut r = rig(true);
        let g = r
            .shared
            .claim_on(&hello("window", None), SharePath::Tunnel)
            .unwrap();
        let now_us = b(1) / 10;
        r.shared
            .push_video(g, unit(true, 1_000_000, 9), now_us - arrived_ago_us);
        r.decode_all();
        let jobs = r.run(1, 1);
        assert_eq!(
            jobs[0].width == 4,
            shows,
            "arrived {arrived_ago_us} us ago: shown = {shows}"
        );
    }
}

#[test]
fn a_refused_sound_rate_plays_the_picture_alone() {
    let mut r = rig(true);
    // The hello's own check refuses such a rate; the stage refuses it too.
    let mut h = hello("odd", Some(48_000));
    h.audio.as_mut().unwrap().rate = 0;
    let g = r.shared.claim(&h).unwrap();
    let now_us = b(1) / 10;
    r.shared
        .push_video(g, unit(true, now_us - 400_000, 3), now_us - 400_000);
    r.decode_all();
    let jobs = r.run(1, 1);
    assert_eq!(jobs[0].width, 4, "placed by arrival, with no sound");
    assert_eq!(r.shared.status().state, STATE_PLAYING);
}

/// A clock that only moves when the loop sleeps (paced virtual time), with
/// one optional jump forward (a stalled thread).
struct Paced {
    now: i64,
    limit: i64,
    jump: Option<(i64, i64)>,
    shared: Arc<ShareShared>,
}

impl VbanClock for Paced {
    fn now_100ns(&mut self) -> i64 {
        if let Some((at, to)) = self.jump
            && self.now >= at
        {
            self.now = to;
            self.jump = None;
        }
        self.now
    }
    fn sleep_100ns(&mut self, d_100ns: i64) {
        self.now += d_100ns;
        if self.now >= self.limit {
            self.shared.stop();
        }
    }
    fn slew_owed_100ns(&self) -> i64 {
        0
    }
    fn label_100ns(&self, t_100ns: i64) -> i64 {
        t_100ns
    }
}

fn run_loop(jump: Option<(i64, i64)>, limit: i64) -> (Vec<i64>, Arc<ShareShared>) {
    let Rig {
        bus,
        shared,
        mut input,
    } = rig(true);
    let mut clock = Paced {
        now: b(0) + 1,
        limit,
        jump,
        shared: shared.clone(),
    };
    run_share_loop(&mut input, &bus, &mut clock);
    let stamps = drain(&bus).iter().map(|j| j.video_tc_100ns).collect();
    (stamps, shared)
}

#[test]
fn the_loop_services_every_boundary_until_stopped() {
    let (stamps, shared) = run_loop(None, b(10));
    assert!(!shared.is_running());
    assert_eq!(stamps, (1..=9).map(b).collect::<Vec<_>>());
    assert_eq!(shared.status().resyncs, 0);
    assert_eq!(shared.status().boundaries, 9);
}

#[test]
fn a_stall_of_more_than_eight_boundaries_is_one_resync() {
    // At b(3) the clock jumps to b(20): one resync onto the floor, no burst.
    let (stamps, shared) = run_loop(Some((b(3), b(20) + 5)), b(23));
    assert_eq!(shared.status().resyncs, 1);
    // The jump is read before b(3) is serviced.
    assert_eq!(stamps, vec![b(1), b(2), b(20), b(21), b(22)]);
}

/// The clock steps back three boundaries: the grid is latched again, no
/// boundary waits for the clock to catch up.
#[test]
fn a_backward_clock_step_latches_the_grid_again() {
    let (_, shared) = run_loop(Some((b(5), b(2) + 5)), b(10));
    // b(1)..=b(4), then b(3)..=b(9).
    assert_eq!(shared.status().boundaries, 11);
    assert_eq!(shared.status().resyncs, 0);
}

/// #360 (design 7565485943 b): a sound track that delivers nothing at all
/// must not freeze the picture.
#[test]
fn a_share_whose_announced_sound_never_comes_still_shows_its_pictures() {
    let mut r = rig(true);
    let g = r.shared.claim(&hello("NB", Some(48_000))).unwrap();
    let due_us = b(1) / 10 - 400_000;
    for k in 0..4u8 {
        let ts = due_us + i64::from(k) * 33_333;
        r.shared.push_video(g, unit(k == 0, ts, k + 1), ts);
    }
    r.decode_all();
    let jobs = r.run(1, 4);
    let fills: Vec<u8> = jobs.iter().map(|j| j.video.expect_cpu()[0]).collect();
    assert_eq!(fills, vec![1, 2, 3, 4]);
    assert!(jobs.iter().all(|j| j.live));
    assert!(
        jobs.iter()
            .all(|j| j.audio[0].data.iter().all(|&x| x == 0.0))
    );
    assert_eq!(r.shared.status().state, STATE_BUFFERING);
}

#[test]
fn a_new_sound_rate_restarts_the_sound_and_keeps_the_picture() {
    let mut r = rig(true);
    let g = r.shared.claim(&hello("NB", Some(48_000))).unwrap();
    let due_us = b(1) / 10 - 400_000;
    r.shared.push_video(g, unit(true, due_us, 7), due_us);
    r.decode_all();
    for k in 0..45 {
        r.shared.push_audio(g, due_us + k * 10_000, &[0.25; 960]);
    }
    r.run(1, 1);
    assert_eq!(r.shared.status().state, STATE_PLAYING);
    r.shared.set_audio_rate(g, 44_100);
    let jobs = r.run(2, 3);
    assert_eq!(r.shared.status().state, STATE_BUFFERING);
    assert!(jobs.iter().all(|j| j.video.expect_cpu()[0] == 7));
    for k in 0..45 {
        r.shared.push_audio(g, due_us + k * 10_000, &[0.25; 882]);
    }
    let jobs = r.run(4, 5);
    assert_eq!(r.shared.status().state, STATE_PLAYING);
    assert!((jobs[1].audio[0].data[3_000] - 0.25).abs() < 0.01);
}

#[test]
fn a_new_session_never_inherits_the_old_one_s_sound_or_faults() {
    let mut r = rig(true);
    let g = r.shared.claim(&hello("a", Some(48_000))).unwrap();
    for k in 0..45 {
        r.shared.push_audio(g, k * 10_000, &[0.25; 960]);
    }
    r.run(1, 3);
    assert_eq!(r.shared.status().state, STATE_PLAYING);
    // Both between two boundaries; the new one has no sound.
    r.shared.release(g);
    let g2 = r.shared.claim(&hello("window", None)).unwrap();
    let now_us = b(4) / 10;
    r.shared
        .push_video(g2, unit(true, now_us - 400_000, 3), now_us - 400_000);
    r.decode_all();
    let jobs = r.run(4, 7);
    assert!(
        jobs[0].audio[0].data[0].abs() > 0.2,
        "the held block leaves"
    );
    assert_eq!(jobs[0].audio[0].data[3_199], 0.0, "faded out");
    assert!(
        jobs[1..]
            .iter()
            .all(|j| j.audio[0].data.iter().all(|&x| x == 0.0))
    );
    assert!(jobs.iter().all(|j| j.width == 4));
    assert_eq!(r.shared.status().underruns, 0);
}

/// The sound stage runs on the boundaries' own time, in seconds: the same
/// sound through a stage stepped by hand gives the same correction.
#[test]
fn the_sound_stage_is_stepped_in_seconds() {
    use crate::screen_share::audio_stage::AudioStage;
    use crate::screen_share::playout::Playout;
    let mut r = rig(false);
    let g = r.shared.claim(&hello("NB", Some(48_000))).unwrap();
    let mut stage = AudioStage::new();
    stage.start(48_000, 1).unwrap();
    let mut playout = Playout::with_epoch(48_000, 1);
    let push = |r: &Rig, p: &mut Playout, frames: usize| {
        r.shared.push_audio(g, 0, &vec![0.25; 2 * frames]);
        p.push(0, &vec![0.25; 2 * frames]);
    };
    push(&r, &mut playout, 19_200);
    let mut at = b(1);
    for k in 0..900 {
        // 200 ms too deep from the second boundary on.
        push(&r, &mut playout, if k == 1 { 11_200 } else { 1_600 });
        r.input.service(at, &r.bus);
        stage.step(at as f64 / 1e7, &mut playout);
        at = strict_next_boundary_100ns(at, GENLOCK_GRID_FPS);
    }
    let want = stage.status().ppm;
    assert!(want.abs() > 1.0, "no correction to compare: {want}");
    assert_eq!(r.shared.status().ppm, want);
}

#[test]
fn a_gap_in_the_sound_is_logged_once_and_running_sound_never() {
    let mut r = rig(false);
    let g = r.shared.claim(&hello("NB", Some(48_000))).unwrap();
    for k in 0..45 {
        r.shared.push_audio(g, k * 10_000, &[0.25; 960]);
    }
    let gap = "a gap in the sound";
    let text = logged(|| drop(r.run(1, 8)));
    assert_eq!(r.shared.status().state, STATE_PLAYING);
    assert_eq!(text.matches(gap).count(), 0, "{text}");
    let text = logged(|| drop(r.run(9, 40)));
    assert_eq!(r.shared.status().underruns, 1);
    assert_eq!(text.matches(gap).count(), 1, "{text}");
}
