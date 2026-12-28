//! #209 `SP-program` sender: what [`ProgramOutput`] puts on the wire for a
//! forwarded source boundary, for its own standby pair and (#215) for a mixed
//! window boundary, the per-boundary check timing, and the sender thread end
//! to end on a settable clock. #279: each pair goes out in the serve of the
//! boundary after it, with the picture the test puts into the feed as the
//! graphics card's readback (`program_output_tests_ndi.rs` has the delay
//! line's own tests; the picture itself is the compositor's, `sp-gpu`).
//! Wired via `#[cfg(test)] #[path = "program_output_tests.rs"] mod tests;`.

use super::*;
use crate::playback::frame_buf::SharedFrame;
use crate::playback::program_bus::{PROGRAM_NDI_NAME, ProgramBus, ProgramJob};
use crate::playback::program_transition::{MixJob, crossfade_gains};
use crate::playback::submit_handoff::SubmitJob;
use crate::playback::wallclock::WallClock;
use sp_core::genlock::{GENLOCK_GRID_FPS, floor_boundary_100ns, strict_next_boundary_100ns};
use sp_ndi::test_util::MockNdiBackend;
use sp_ndi::{AudioFrame, NdiSender};
use std::sync::Arc;
use std::time::Duration;

const T0: i64 = 17_900_000_000_000_000;

fn output(w: u32, h: u32) -> (Arc<MockNdiBackend>, ProgramOutput<MockNdiBackend>) {
    let backend = Arc::new(MockNdiBackend::new());
    let sender = NdiSender::new_with_clocking(backend.clone(), PROGRAM_NDI_NAME, false, false)
        .expect("mock sender");
    (backend, ProgramOutput::new(sender, w, h))
}

#[test]
fn a_standby_pair_is_one_silent_block_then_the_uyva_black_on_its_boundary() {
    let (backend, mut out) = output(4, 2);
    let (stamp, next) = (at(0), at(1));
    assert_eq!(
        out.submit(ProgramJob::Standby { stamp_100ns: stamp }),
        stamp
    );
    out.submit(ProgramJob::Standby { stamp_100ns: next });
    assert_eq!(
        backend.calls(),
        vec![
            "send_create_with_clocking(SP-program,false,false)".to_string(),
            "send_audio(42,sr=48000,ch=2,spc=1600)".to_string(),
            "send_video_async(42,UYVA,4x2,stride=8,30/1)".to_string(),
        ],
        "a paced sender (no video clocking), audio first, UYVA (#388) on the 30/1 grid"
    );
    assert_eq!(backend.video_timecodes(), vec![stamp]);
    assert_eq!(
        backend.audio_timecodes(),
        vec![stamp],
        "#224: the program's own block is stamped on its boundary, never the submit instant"
    );
    let planar = backend.last_audio_planar();
    assert_eq!(planar.len(), 3200);
    assert!(planar.iter().all(|&s| s == 0.0), "silence");
    assert_eq!(
        backend.last_async_video_slice().map(|(_, len)| len),
        Some(4 * 2 * 3),
        "#388: the UYVA black of the configured size"
    );
    let wire = out.wire_frame().expect("the black went out");
    assert_eq!(wire[..16], [128, 16, 128, 16].repeat(4)[..], "black pairs");
    assert_eq!(wire[16..], [255; 8], "opaque: the standby is the black");
}

#[test]
fn a_forwarded_boundary_keeps_its_audio_and_stamps() {
    // #223: an 8×2 source on a 4×2 program: NDI sends the program's size.
    let (backend, mut out) = output(4, 2);
    let job = pair(8, &[7u8; 24], at(0), at(0) + 77, 0.5);
    let read = SharedFrame::new(vec![9u8; 24]);
    out.max.ndi.push(at(0), read.clone());
    assert_eq!(out.submit(ProgramJob::Source(job)), at(0));
    out.submit(ProgramJob::Standby { stamp_100ns: at(1) });
    assert_eq!(backend.video_timecodes(), vec![at(0)]);
    assert_eq!(
        backend.audio_timecodes(),
        vec![at(0) + 77],
        "the source's own stamp"
    );
    assert!(out.wire_frame().is_some_and(|wire| wire.ptr_eq(&read)));
    assert!(backend.last_audio_planar().iter().all(|&s| s == 0.5));
    assert_eq!(
        pictures(&backend),
        ["send_video_async(42,UYVA,4x2,stride=8,30/1)"]
    );
}

/// #223: `SP-program` is always 1920×1080 (the owner's rule): the production
/// output's picture, its black included, whatever its source's size.
#[test]
fn the_production_output_sends_1920x1080() {
    let backend = Arc::new(MockNdiBackend::new());
    let sender = NdiSender::new_with_clocking(backend.clone(), PROGRAM_NDI_NAME, false, false)
        .expect("mock sender");
    let mut out = ProgramOutput::fhd(sender);
    out.submit(ProgramJob::Source(pair(8, &[7u8; 24], at(0), at(0), 0.5)));
    out.submit(ProgramJob::Standby { stamp_100ns: at(1) });
    assert_eq!(
        pictures(&backend),
        ["send_video_async(42,UYVA,1920x1080,stride=3840,30/1)"]
    );
    assert_eq!(out.wire_frame().map(|wire| wire.len()), Some(6_220_800));
}

#[test]
fn connections_and_flush_reach_the_program_sender() {
    let (backend, mut out) = output(4, 2);
    backend.set_connection_count(3);
    assert_eq!(out.connections(), 3);
    out.flush();
    assert_eq!(
        backend.calls().last().map(String::as_str),
        Some("send_video_flush(42)")
    );
}

#[test]
fn the_sender_checks_one_ms_after_the_next_boundary() {
    let b0 = floor_boundary_100ns(T0, GENLOCK_GRID_FPS);
    let b1 = strict_next_boundary_100ns(b0, GENLOCK_GRID_FPS);
    assert_eq!(
        next_check_wait(b0),
        Duration::from_nanos(((b1 - b0 + CHECK_AFTER_BOUNDARY_100NS) * 100) as u64)
    );
    assert_eq!(
        next_check_wait(b0 + 5),
        Duration::from_nanos(((b1 - b0 - 5 + CHECK_AFTER_BOUNDARY_100NS) * 100) as u64)
    );
    assert_eq!(CHECK_AFTER_BOUNDARY_100NS, 10_000, "1 ms");
}

#[test]
fn the_program_wall_ticks_once_per_grid_boundary_not_per_wake() {
    let b = |k: i64| {
        let mut x = floor_boundary_100ns(T0, GENLOCK_GRID_FPS);
        for _ in 0..k {
            x = strict_next_boundary_100ns(x, GENLOCK_GRID_FPS);
        }
        x
    };
    let mut t = BoundaryTicker::default();
    assert_eq!(t.advance(b(10) + 5), 0, "the first wake only anchors");
    assert_eq!(
        t.advance(b(10) + 20_000),
        0,
        "a second wake in the same slot"
    );
    assert_eq!(t.advance(b(11) + 10_000), 1, "one boundary passed");
    assert_eq!(t.advance(b(11) + 30_000), 0, "woken again, same boundary");
    assert_eq!(
        t.advance(b(14) + 10_000),
        3,
        "a stall: three boundaries owed"
    );
    assert_eq!(t.advance(b(5)), 0, "a backward read owes nothing");
    assert_eq!(
        t.advance(b(15) + 10_000),
        1,
        "and does not move the anchor back"
    );
    assert_eq!(
        t.advance(b(15 + 100)),
        MAX_TICKS_PER_WAKE,
        "a long stall is capped"
    );
    assert_eq!(t.advance(b(116)), 1, "counted from the capped wake");
}

#[test]
fn the_sender_thread_fills_a_sourceless_program_and_stops_flushed() {
    let (backend, out) = output(4, 2);
    let bus = Arc::new(ProgramBus::new());
    let b0 = floor_boundary_100ns(T0, GENLOCK_GRID_FPS);
    let b1 = strict_next_boundary_100ns(b0, GENLOCK_GRID_FPS);
    let (wall, clock) = WallClock::settable(b0 + CHECK_AFTER_BOUNDARY_100NS);
    // Every wait is bounded: a mutant that never stops the loop fails this test
    // after 20 s instead of hanging the mutation gate into its 300 s timeout.
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let thread = {
        let bus = bus.clone();
        std::thread::spawn(move || {
            let (mut out, mut wall) = (out, wall);
            run_program_loop(&mut out, &bus, &mut wall);
            let _ = done_tx.send(());
            // Hand the output back so its sender outlives the call-log check
            // below (dropping it here would append `send_destroy`).
            out
        })
    };
    let wait_for = |n: u64| {
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while bus.status().health.submitted < n && std::time::Instant::now() < deadline {
            std::thread::yield_now();
        }
    };
    wait_for(1); // b0 filled, held
    clock.set(b1 + CHECK_AFTER_BOUNDARY_100NS);
    wait_for(2); // b1 filled, b0 sent
    bus.stop();
    done_rx
        .recv_timeout(Duration::from_secs(20))
        .expect("the sender thread exits once the bus is stopped");
    let _out = thread.join().unwrap();
    assert_eq!(
        backend.video_timecodes(),
        vec![b0],
        "exactly the one boundary before the last"
    );
    let st = bus.status();
    assert_eq!(st.health.submitted, 2);
    assert_eq!(st.health.filled, 2);
    let calls = backend.calls();
    assert!(calls.contains(&"send_get_no_connections(42,0)".to_string()));
    assert_eq!(
        calls.last().map(String::as_str),
        Some("send_video_flush(42)")
    );
}

#[test]
fn the_sender_thread_ticks_its_wall_once_per_boundary_passed() {
    // The loop wakes several times per boundary (a job, an idle check); its
    // wall must still tick once per grid boundary passed, like the pacer
    // walls, or it slews a UTC step in faster than the stamps (#209 review).
    let (backend, out) = output(4, 2);
    let bus = Arc::new(ProgramBus::new());
    let b0 = floor_boundary_100ns(T0, GENLOCK_GRID_FPS);
    let b3 = (0..3).fold(b0, |x, _| strict_next_boundary_100ns(x, GENLOCK_GRID_FPS));
    let (wall, clock) = WallClock::settable(b0 + CHECK_AFTER_BOUNDARY_100NS);
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let thread = {
        let bus = bus.clone();
        std::thread::spawn(move || {
            let (mut out, mut wall) = (out, wall);
            run_program_loop(&mut out, &bus, &mut wall);
            let _ = done_tx.send(());
            wall
        })
    };
    let wait_for = |n: u64| {
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while bus.status().health.submitted < n && std::time::Instant::now() < deadline {
            std::thread::yield_now();
        }
    };
    wait_for(1); // b0 filled and sent
    clock.set(b3 + CHECK_AFTER_BOUNDARY_100NS); // three boundaries pass at once
    wait_for(4); // b1..b3 filled and sent
    bus.stop();
    done_rx
        .recv_timeout(Duration::from_secs(20))
        .expect("the sender thread exits once the bus is stopped");
    let wall = thread.join().unwrap();
    assert_eq!(
        backend.video_timecodes().len(),
        3,
        "b0..b2, one pair per boundary, b3 held"
    );
    assert_eq!(
        wall.frames_since_resample(),
        3,
        "three boundaries passed = three ticks, however often the loop woke"
    );
}

// ---- #215: one boundary inside a transition window (`ProgramJob::Mix`) ------

/// Two 4×2 NV12 pictures.
const FROM_4X2: [u8; 12] = [16, 32, 64, 100, 128, 200, 235, 0, 128, 128, 90, 240];
const TO_4X2: [u8; 12] = [235, 16, 64, 101, 0, 255, 16, 255, 16, 240, 128, 128];

/// The k-th grid boundary after `floor(T0)`.
fn at(k: usize) -> i64 {
    let mut x = floor_boundary_100ns(T0, GENLOCK_GRID_FPS);
    for _ in 0..k {
        x = strict_next_boundary_100ns(x, GENLOCK_GRID_FPS);
    }
    x
}

/// A source's boundary pair: a `width`×2 NV12 picture of `pixels` and one
/// stereo 1600-frame block carrying `level`, its audio stamped `audio_tc`.
fn pair(width: u32, pixels: &[u8], stamp: i64, audio_tc: i64, level: f32) -> SubmitJob {
    SubmitJob {
        width,
        height: 2,
        stride: width,
        video: SharedFrame::new(pixels.to_vec()).into(),
        audio: vec![AudioFrame {
            data: vec![level; 3200],
            channels: 2,
            sample_rate: 48_000,
            timecode_100ns: None,
        }],
        video_tc_100ns: stamp,
        audio_tc_100ns: audio_tc,
        live: true,
        media_pts_100ns: None,
        blend: None,
    }
}

fn mix_at(
    stamp: i64,
    from: Option<SubmitJob>,
    to: Option<SubmitJob>,
    slot: u32,
    n_slots: u32,
) -> MixJob {
    MixJob {
        stamp_100ns: stamp,
        from,
        to,
        slot,
        n_slots,
    }
}

/// Every sample of the last block sent (both channels) is `want(frame)`.
fn assert_block(backend: &MockNdiBackend, want: impl Fn(u64) -> f32) {
    let planar = backend.last_audio_planar();
    assert_eq!(planar.len(), 3200, "one stereo 1600-frame block");
    let (left, right) = planar.split_at(1600);
    for (i, (&l, &r)) in left.iter().zip(right).enumerate() {
        let w = want(i as u64);
        assert_eq!((l, r), (w, w), "frame {i}");
    }
}

/// The video send calls, in order.
fn pictures(backend: &MockNdiBackend) -> Vec<String> {
    backend
        .calls()
        .into_iter()
        .filter(|c| c.starts_with("send_video_async("))
        .collect()
}

#[test]
fn a_mix_submits_the_crossfaded_block_then_its_picture_on_its_boundary() {
    let (backend, mut out) = output(4, 2);
    let stamp = at(0);
    let from = pair(4, &FROM_4X2, stamp, stamp + 11, 0.25);
    let to = pair(4, &TO_4X2, stamp, stamp + 22, 0.5);
    let read = SharedFrame::new(vec![9u8; 24]);
    out.max.ndi.push(stamp, read.clone());
    let mix = mix_at(stamp, Some(from), Some(to), 4, 9);
    assert_eq!(out.submit(ProgramJob::Mix(mix)), stamp);
    out.submit(ProgramJob::Standby { stamp_100ns: at(1) });
    assert_eq!(
        backend.calls(),
        vec![
            "send_create_with_clocking(SP-program,false,false)".to_string(),
            "send_audio(42,sr=48000,ch=2,spc=1600)".to_string(),
            "send_video_async(42,UYVA,4x2,stride=8,30/1)".to_string(),
        ],
        "audio first, then the picture, like any boundary"
    );
    assert_eq!(backend.video_timecodes(), vec![stamp]);
    assert_eq!(
        backend.audio_timecodes(),
        vec![stamp],
        "#224: the program's own mixed block, stamped on the window boundary"
    );
    // Slot 4 of a 9-slot window: samples 6400.. of 14 400 on the one curve.
    assert_block(&backend, |i| {
        let (g_from, g_to) = crossfade_gains(4 * 1600 + i, 9 * 1600);
        g_from * 0.25 + g_to * 0.5
    });
    assert!(
        out.wire_frame().is_some_and(|wire| wire.ptr_eq(&read)),
        "the compositor's fade as read back"
    );
}

#[test]
fn a_missing_side_mixes_against_silence_and_no_side_is_the_standby() {
    let (backend, mut out) = output(4, 2);
    // The incoming side is missing (its source stalled past the grace).
    let from = pair(4, &FROM_4X2, at(0), at(0) + 11, 0.25);
    out.submit(ProgramJob::Mix(mix_at(at(0), Some(from), None, 4, 9)));
    // The outgoing side is missing (a fade up from nothing).
    let to = pair(4, &TO_4X2, at(1), at(1) + 22, 0.5);
    out.submit(ProgramJob::Mix(mix_at(at(1), None, Some(to), 0, 9)));
    assert_block(&backend, |i| {
        let (g_from, g_to) = crossfade_gains(4 * 1600 + i, 9 * 1600);
        g_from * 0.25 + g_to * 0.0
    });
    // A mix with neither side (the bus never queues one) goes out as the
    // program's own standby pair.
    out.submit(ProgramJob::Mix(mix_at(at(2), None, None, 5, 9)));
    assert_block(&backend, |i| {
        let (g_from, g_to) = crossfade_gains(i, 9 * 1600);
        g_from * 0.0 + g_to * 0.5
    });
    assert_eq!(out.mix_run, MixRun::default(), "it ends the run");
    out.submit(ProgramJob::Standby { stamp_100ns: at(3) });
    assert_block(&backend, |_| 0.0);
    assert_eq!(backend.video_timecodes(), vec![at(0), at(1), at(2)]);
    assert_eq!(
        backend.audio_timecodes(),
        vec![at(0), at(1), at(2)],
        "#224: every block the program makes is stamped on its boundary"
    );
}

#[test]
fn a_run_of_mixed_boundaries_is_counted_until_the_next_unmixed_boundary() {
    // Review round 1: the sender logs ONE line per fade, when the first
    // unmixed boundary after it is served (its last one goes out there).
    let (_backend, mut out) = output(4, 2);
    let from = pair(4, &FROM_4X2, at(0), at(0), 0.25);
    let to = pair(4, &TO_4X2, at(0), at(0), 0.5);
    let mix = |k: usize, slot| {
        ProgramJob::Mix(mix_at(at(k), Some(from.clone()), Some(to.clone()), slot, 9))
    };
    out.submit(mix(0, 0));
    assert_eq!(out.mix_run.boundaries, 0, "held");
    out.submit(mix(1, 1));
    out.submit(mix(2, 2));
    assert_eq!(out.mix_run.boundaries, 2, "two mixed boundaries went out");
    out.submit(ProgramJob::Standby { stamp_100ns: at(3) });
    assert_eq!(
        out.mix_run,
        MixRun::default(),
        "the run ended and was logged"
    );
}

/// #221 review round 2: with no NDI SDK there is no `SP-program` sender, so
/// nothing ever polls its receivers. The bus then reads a polled 0 at once,
/// so `GET /api/v1/program` names "no NDI receiver on SP-program" instead of
/// waiting forever for a first poll (and the missing receiver is logged).
/// Windows only: the thread start is Windows code.
#[cfg(windows)]
#[test]
fn no_ndi_sdk_reads_as_a_polled_zero() {
    let bus = Arc::new(ProgramBus::new());
    spawn_program_thread(None, bus.clone());
    let health = bus.status().health;
    assert!(health.receivers_polled, "no sender: nothing will ever poll");
    assert_eq!(health.connections, 0);
}
