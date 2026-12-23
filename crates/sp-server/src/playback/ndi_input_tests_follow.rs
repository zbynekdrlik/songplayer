//! #357: the NDI input's receive backend follows the NDI runtime span. When
//! the span moves on, the pair and the backend are let go off the grid
//! thread, the input offers its standby pair (no fill), and once a backend
//! is built on the new span the input reconnects through IT. No create or
//! destroy runs on the grid thread (`ndi-input` here), read from the mocks'
//! `calls_by_thread`. A child of `ndi_input_tests.rs`, sharing its rig.

use std::sync::{Arc, Mutex};
use std::thread;

use super::*;
use crate::playback::ndi_input::{
    INPUT_CLOSE_THREAD, INPUT_HOLD_THROUGH_REINIT, INPUT_OPEN_THREAD, InputFollow,
};
use crate::playback::ndi_runtime::follow::{EpochNow, Open, SpanFollow};
use crate::playback::ndi_runtime::link::NdiLink;
use sp_ndi::test_util::MockNdiReceiveBackend;

/// The grid thread's name in production.
const GRID: &str = "ndi-input";

/// One mock receive backend per span: the open helper builds the one of the
/// span it got (span `k` → `backends[k - 1]`).
struct Spans {
    link: Arc<NdiLink<u32>>,
    backends: Vec<Arc<MockNdiReceiveBackend>>,
}

fn mock() -> Arc<MockNdiReceiveBackend> {
    let mock = Arc::new(MockNdiReceiveBackend::default());
    mock.set_connections(1);
    mock.set_video_frames(source_frames(60, 30));
    mock.set_video_schedule((0..60).map(Some).collect());
    mock.set_audio(
        ramp_audio(),
        2,
        INPUT_AUDIO_SAMPLES,
        INPUT_AUDIO_SAMPLES * 4,
    );
    mock
}

impl Spans {
    fn new(n: usize) -> Self {
        Self {
            link: Arc::new(NdiLink::new()),
            backends: (0..n).map(|_| mock()).collect(),
        }
    }

    fn follow(&self) -> InputFollow {
        let reader = self.link.clone();
        let epoch: EpochNow = Arc::new(move || reader.epoch());
        let (link, backends) = (self.link.clone(), self.backends.clone());
        let open: Open<Arc<dyn NdiReceiveBackend>> = Arc::new(move |after| {
            let (epoch, span) = link.wait_runtime(after)?;
            let backend = backends[*span as usize - 1].clone();
            Some((epoch, backend as Arc<dyn NdiReceiveBackend>))
        });
        SpanFollow::new(epoch, open, INPUT_OPEN_THREAD)
    }
}

/// An enabled input on program with no backend, following `spans`.
fn following(spans: &Spans) -> (NdiInput, Arc<ProgramBus>) {
    let bus = Arc::new(ProgramBus::new());
    bus.select_initial(PROGRAM_INPUT_ID, None);
    let shared = bus.input().clone();
    shared.set_settings(enabled());
    let input = NdiInput::new(None, shared, 2, 4).with_follow(spans.follow());
    (input, bus)
}

/// Service boundaries until `done` holds (1 ms apart), bounded; the jobs.
fn serve_until(
    input: &mut NdiInput,
    bus: &ProgramBus,
    next: &mut usize,
    mut done: impl FnMut(&NdiInput) -> bool,
) -> Vec<SubmitJob> {
    let mut jobs = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done(input) {
        assert!(Instant::now() < deadline, "the input never got there");
        *next += 1;
        input.service(b(*next), bus);
        jobs.extend(drain(bus));
        thread::sleep(Duration::from_millis(1));
    }
    jobs
}

fn calls_on(mock: &MockNdiReceiveBackend, what: &str) -> Vec<String> {
    mock.calls_by_thread()
        .into_iter()
        .filter(|(call, _)| call.starts_with(what))
        .map(|(_, thread)| thread)
        .collect()
}

#[test]
fn with_no_span_the_input_offers_standby_and_connects_once_a_backend_is_built() {
    let spans = Spans::new(1);
    let link = spans.link.clone();
    let first = spans.backends[0].clone();
    let jobs = thread::Builder::new()
        .name(GRID.into())
        .spawn(move || {
            let (mut input, bus) = following(&spans);
            let mut k = 0;
            let mut jobs = Vec::new();
            for _ in 0..10 {
                k += 1;
                input.service(b(k), &bus);
                jobs.extend(drain(&bus));
            }
            assert!(input.backend.is_none(), "no span, no backend");
            link.publish(Arc::new(1));
            jobs.extend(serve_until(&mut input, &bus, &mut k, |i| i.sync.is_some()));
            jobs.extend(serve_until(&mut input, &bus, &mut k, |i| {
                i.shared().status(&enabled()).frames_received > 0
            }));
            (jobs, k)
        })
        .unwrap()
        .join()
        .unwrap();
    let (jobs, served) = jobs;
    assert_eq!(jobs.len(), served, "one pair per boundary, never a fill");
    assert!(
        jobs[..10].iter().all(|j| !j.live),
        "standby while no backend"
    );
    assert!(jobs.iter().any(|j| j.live), "live once connected");
    assert_eq!(
        calls_on(&first, "recv_create"),
        vec!["ndi-input-connect".to_string()],
        "the connect ran on its helper, through the span's backend"
    );
}

#[test]
fn a_moved_span_lets_the_pair_and_backend_go_off_the_grid_and_reconnects_on_the_new_backend() {
    let spans = Spans::new(2);
    spans.link.publish(Arc::new(1));
    let (link, first, second) = (
        spans.link.clone(),
        spans.backends[0].clone(),
        spans.backends[1].clone(),
    );
    let gone = Arc::new(Mutex::new(None));
    let gone_in = gone.clone();
    let (jobs, served) = thread::Builder::new()
        .name(GRID.into())
        .spawn(move || {
            let (mut input, bus) = following(&spans);
            let mut k = 0;
            let mut jobs = serve_until(&mut input, &bus, &mut k, |i| i.sync.is_some());
            let weak = Arc::downgrade(input.backend.as_ref().unwrap());
            link.drain();
            k += 1;
            input.service(b(k), &bus);
            jobs.extend(drain(&bus));
            assert!(
                input.sync.is_none(),
                "the pair let go at the first boundary"
            );
            assert!(input.backend.is_none(), "and the backend");
            assert!(!input.shared().is_connected());
            // `spans.backends`, the open closure's copy and the test's own
            // `first` keep one each.
            let rig_holds = 3;
            jobs.extend(serve_until(&mut input, &bus, &mut k, |_| {
                weak.strong_count() <= rig_holds
            }));
            *gone_in.lock().unwrap() = Some(weak.strong_count());
            link.publish(Arc::new(2));
            jobs.extend(serve_until(&mut input, &bus, &mut k, |i| i.sync.is_some()));
            input.disconnect(); // the stop path: its close runs on the helper
            (jobs, k)
        })
        .unwrap()
        .join()
        .unwrap();
    assert_eq!(jobs.len(), served, "one pair per boundary, never a fill");
    assert_eq!(
        *gone.lock().unwrap(),
        Some(3),
        "the input let its handle go"
    );
    assert_eq!(
        calls_on(&first, "recv_destroy"),
        vec![INPUT_CLOSE_THREAD.to_string()],
        "the old pair closed on the close helper"
    );
    assert_eq!(
        calls_on(&second, "recv_create"),
        vec!["ndi-input-connect".to_string()],
        "the reconnect went through the new span's backend"
    );
    for mock in [&first, &second] {
        assert!(
            mock.calls_by_thread()
                .iter()
                .filter(|(call, _)| call.contains("_create(") || call.contains("_destroy("))
                .all(|(_, t)| t != GRID),
            "no SDK create or destroy on the grid thread (captures are its job)"
        );
    }
}

#[test]
fn an_input_with_no_follow_keeps_its_backend_and_its_no_sdk_rule() {
    let mut rig = raw_rig(vec![], vec![]);
    rig.input.backend = None;
    rig.input.apply_settings(b(1));
    assert_eq!(rig.input.retry_at, i64::MAX, "no SDK: never retried");
    assert!(rig.input.pending.is_none());
}

#[test]
fn a_following_input_with_no_backend_yet_schedules_no_never_retry() {
    let spans = Spans::new(1);
    let (mut input, _bus) = following(&spans);
    input.apply_settings(b(1));
    assert_ne!(input.retry_at, i64::MAX, "the backend is on its way");
    assert!(input.pending.is_none(), "no connect without a backend");
    spans.link.stop();
}

/// A receive backend that records the thread its LAST handle was dropped on
/// (the drop of a production backend can be the span's `NDIlib_destroy`).
struct DropProbe {
    inner: Arc<MockNdiReceiveBackend>,
    dropped_on: Arc<Mutex<Option<String>>>,
}

impl Drop for DropProbe {
    fn drop(&mut self) {
        let thread = thread::current().name().unwrap_or("?").to_string();
        if let Ok(mut on) = self.dropped_on.lock() {
            *on = Some(thread);
        }
    }
}

impl NdiReceiveBackend for DropProbe {
    fn find_source_names(&self, wait_ms: u32) -> Vec<String> {
        self.inner.find_source_names(wait_ms)
    }
    fn recv_create(&self, source_name: &str, recv_name: &str) -> Result<usize, sp_ndi::NdiError> {
        self.inner.recv_create(source_name, recv_name)
    }
    fn recv_destroy(&self, recv: usize) {
        self.inner.recv_destroy(recv)
    }
    fn recv_connections(&self, recv: usize) -> i32 {
        self.inner.recv_connections(recv)
    }
    fn framesync_create(&self, recv: usize) -> Result<usize, sp_ndi::NdiError> {
        self.inner.framesync_create(recv)
    }
    fn framesync_destroy(&self, fs: usize) {
        self.inner.framesync_destroy(fs)
    }
    fn framesync_capture_video(&self, fs: usize) -> sp_ndi::receive::NDIlib_video_frame_v2_recv_t {
        self.inner.framesync_capture_video(fs)
    }
    fn framesync_free_video(
        &self,
        fs: usize,
        frame: &mut sp_ndi::receive::NDIlib_video_frame_v2_recv_t,
    ) {
        self.inner.framesync_free_video(fs, frame)
    }
    fn framesync_capture_audio(
        &self,
        fs: usize,
        sample_rate: i32,
        channels: i32,
        samples: i32,
    ) -> sp_ndi::receive::NDIlib_audio_frame_v2_t {
        self.inner
            .framesync_capture_audio(fs, sample_rate, channels, samples)
    }
    fn framesync_free_audio(
        &self,
        fs: usize,
        frame: &mut sp_ndi::receive::NDIlib_audio_frame_v2_t,
    ) {
        self.inner.framesync_free_audio(fs, frame)
    }
    fn framesync_audio_queue_depth(&self, fs: usize) -> i32 {
        self.inner.framesync_audio_queue_depth(fs)
    }
}

#[test]
fn the_input_lets_its_backend_go_on_the_close_helper_never_on_the_grid() {
    // Disabled: no pair, so the input is the backend's only holder and its
    // drop is the backend's last.
    let link: Arc<NdiLink<u32>> = Arc::new(NdiLink::new());
    let dropped_on = Arc::new(Mutex::new(None));
    let reader = link.clone();
    let epoch: EpochNow = Arc::new(move || reader.epoch());
    let (waiter, probe_drops) = (link.clone(), dropped_on.clone());
    let open: Open<Arc<dyn NdiReceiveBackend>> = Arc::new(move |after| {
        let (epoch, _span) = waiter.wait_runtime(after)?;
        let probe = DropProbe {
            inner: mock(),
            dropped_on: probe_drops.clone(),
        };
        Some((epoch, Arc::new(probe) as Arc<dyn NdiReceiveBackend>))
    });
    link.publish(Arc::new(1));
    let grid_link = link.clone();
    thread::Builder::new()
        .name(GRID.into())
        .spawn(move || {
            let bus = Arc::new(ProgramBus::new());
            let shared = bus.input().clone();
            let mut input = NdiInput::new(None, shared, 2, 4).with_follow(SpanFollow::new(
                epoch,
                open,
                INPUT_OPEN_THREAD,
            ));
            let mut k = 0;
            serve_until(&mut input, &bus, &mut k, |i| i.backend.is_some());
            grid_link.drain();
            k += 1;
            input.service(b(k), &bus);
            assert!(input.backend.is_none());
            grid_link.stop();
        })
        .unwrap()
        .join()
        .unwrap();
    wait_for("the backend's last handle is dropped", || {
        dropped_on.lock().unwrap().is_some()
    });
    assert_eq!(
        dropped_on.lock().unwrap().as_deref(),
        Some(INPUT_CLOSE_THREAD),
        "the last handle went on the close helper"
    );
}

// --- #357: the last picture stands in through a re-init ------------------------

/// The pointer of a job's picture (the same `Arc` = the same picture).
fn picture_ptr(job: &SubmitJob) -> *const u8 {
    job.video.expect_cpu().as_ptr()
}

#[test]
fn through_a_reinit_the_last_picture_stands_in_then_live_pictures_follow() {
    let spans = Spans::new(2);
    spans.link.publish(Arc::new(1));
    let (link, second) = (spans.link.clone(), spans.backends[1].clone());
    thread::Builder::new()
        .name(GRID.into())
        .spawn(move || {
            let (mut input, bus) = following(&spans);
            let mut k = 0;
            let jobs = serve_until(&mut input, &bus, &mut k, |i| {
                i.shared().status(&enabled()).frames_received >= 3
            });
            let last_live = jobs.iter().rev().find(|j| j.live).expect("a live picture");
            let (ptr, w, h) = (picture_ptr(last_live), last_live.width, last_live.height);
            link.drain();
            let mut held = Vec::new();
            for _ in 0..5 {
                k += 1;
                input.service(b(k), &bus);
                held.extend(drain(&bus));
            }
            assert_eq!(held.len(), 5, "one pair per boundary through the gap");
            for job in &held {
                assert!(!job.live, "a held picture is never live (#215 cue gate)");
                assert_eq!(
                    (job.width, job.height),
                    (w, h),
                    "the picture, not the black"
                );
                assert_eq!(picture_ptr(job), ptr, "the last picture itself, no copy");
                assert_eq!(job.audio[0].data, vec![0.0; 3200], "with silence");
            }
            let before = input.shared().status(&enabled()).frames_received;
            link.publish(Arc::new(2));
            let after = serve_until(&mut input, &bus, &mut k, |i| {
                i.shared().status(&enabled()).frames_received > before
            });
            assert!(after.iter().any(|j| j.live), "live pictures follow");
            // A live picture ended the hold: a later dropout is the black.
            second.set_connections(0);
            k += 1;
            input.service(b(k), &bus);
            let dropout = drain(&bus);
            assert_eq!(dropout.len(), 1);
            assert_standby(&dropout[0]);
            input.disconnect();
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn the_hold_is_bounded_and_then_the_standby_black_comes() {
    let spans = Spans::new(1);
    spans.link.publish(Arc::new(1));
    let link = spans.link.clone();
    let (mut input, bus) = following(&spans);
    let mut k = 0;
    serve_until(&mut input, &bus, &mut k, |i| {
        i.shared().status(&enabled()).frames_received >= 1
    });
    link.drain();
    let mut gap = Vec::new();
    for _ in 0..(INPUT_HOLD_THROUGH_REINIT + 2) {
        k += 1;
        input.service(b(k), &bus);
        gap.extend(drain(&bus));
    }
    let held = INPUT_HOLD_THROUGH_REINIT as usize;
    assert!(
        gap[..held].iter().all(|j| j.width == 4),
        "held for the bound"
    );
    for job in &gap[held..] {
        assert_standby(job);
    }
    link.stop();
}

#[test]
fn a_settings_change_still_shows_its_standby_not_the_last_picture() {
    let spans = Spans::new(1);
    spans.link.publish(Arc::new(1));
    let (mut input, bus) = following(&spans);
    let mut k = 0;
    serve_until(&mut input, &bus, &mut k, |i| {
        i.shared().status(&enabled()).frames_received >= 1
    });
    input.shared().set_settings(InputSettings {
        enabled: true,
        source: "OTHER (program)".to_string(),
    });
    k += 1;
    input.service(b(k), &bus);
    let jobs = drain(&bus);
    assert_eq!(jobs.len(), 1);
    assert_standby(&jobs[0]);
    input.disconnect();
    spans.link.stop();
}
