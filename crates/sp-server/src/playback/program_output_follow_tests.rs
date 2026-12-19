//! #357: `SP-program`'s sender follows the NDI runtime span. The grid thread
//! (here a thread named `program-output`) never creates or destroys a
//! sender and never waits for one; an old sender is destroyed before its
//! successor exists (the backend refuses a second live sender of one name,
//! #60's trap); every pair submitted meanwhile is skipped and counted.
//!
//! The span is a real `NdiLink` over a fake runtime (`u32`): the tests
//! drain and publish it as the supervisor does.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sp_ndi::test_util::MockNdiBackend;
use sp_ndi::{AudioFrame, FourCCVideoType, NdiBackend, NdiError, NdiSender, PixelFormat};

use super::{
    CLOSE_THREAD, EpochNow, Made, OPEN_RETRY_PASSES, OPEN_THREAD, OpenSender, SenderFollow,
};
use crate::playback::frame_buf::SharedFrame;
use crate::playback::ndi_runtime::link::NdiLink;
use crate::playback::program_bus::{PROGRAM_NDI_NAME, ProgramJob};
use crate::playback::program_output::ProgramOutput;
use crate::playback::submitter::FrameSubmitter;

/// Well under a mutant's timeout.
const BOUND: Duration = Duration::from_secs(5);
/// The grid thread's name in production.
const GRID: &str = "program-output";

/// A backend that records which thread creates and destroys each sender and
/// refuses a create while a sender of the same name lives (the real NDI
/// runtime does, #60).
#[derive(Default)]
struct ThreadNdi {
    inner: MockNdiBackend,
    events: Mutex<Vec<(String, &'static str, usize)>>,
    live: Mutex<HashMap<usize, String>>,
}

impl ThreadNdi {
    fn record(&self, what: &'static str, handle: usize) {
        let thread = std::thread::current().name().unwrap_or("?").to_string();
        self.events.lock().unwrap().push((thread, what, handle));
    }

    fn events(&self) -> Vec<(String, &'static str, usize)> {
        self.events.lock().unwrap().clone()
    }
}

impl NdiBackend for ThreadNdi {
    fn send_create_with_clocking(
        &self,
        name: &str,
        clock_video: bool,
        clock_audio: bool,
    ) -> Result<usize, NdiError> {
        let mut live = self.live.lock().unwrap();
        if live.values().any(|n| n == name) {
            return Err(NdiError::InitFailed);
        }
        let handle = self
            .inner
            .send_create_with_clocking(name, clock_video, clock_audio)?;
        live.insert(handle, name.to_string());
        drop(live);
        self.record("create", handle);
        Ok(handle)
    }

    fn send_destroy(&self, handle: usize) {
        self.inner.send_destroy(handle);
        self.live.lock().unwrap().remove(&handle);
        self.record("destroy", handle);
    }

    fn send_video(
        &self,
        handle: usize,
        four_cc: FourCCVideoType,
        width: i32,
        height: i32,
        stride: i32,
        frame_rate_n: i32,
        frame_rate_d: i32,
        data: &[u8],
        timecode_100ns: Option<i64>,
    ) {
        self.inner.send_video(
            handle,
            four_cc,
            width,
            height,
            stride,
            frame_rate_n,
            frame_rate_d,
            data,
            timecode_100ns,
        )
    }

    unsafe fn send_video_async(
        &self,
        handle: usize,
        four_cc: FourCCVideoType,
        width: i32,
        height: i32,
        stride: i32,
        frame_rate_n: i32,
        frame_rate_d: i32,
        data: &[u8],
        timecode_100ns: Option<i64>,
    ) {
        // SAFETY: the caller's contract is passed on unchanged.
        unsafe {
            self.inner.send_video_async(
                handle,
                four_cc,
                width,
                height,
                stride,
                frame_rate_n,
                frame_rate_d,
                data,
                timecode_100ns,
            )
        }
    }

    fn send_video_flush(&self, handle: usize) {
        self.inner.send_video_flush(handle)
    }

    fn send_audio(
        &self,
        handle: usize,
        sample_rate: i32,
        channels: i32,
        samples_per_channel: i32,
        interleaved: &[f32],
        timecode_100ns: Option<i64>,
    ) {
        self.inner.send_audio(
            handle,
            sample_rate,
            channels,
            samples_per_channel,
            interleaved,
            timecode_100ns,
        )
    }

    fn send_get_no_connections(&self, handle: usize, timeout_ms: u32) -> i32 {
        self.inner.send_get_no_connections(handle, timeout_ms)
    }
}

/// The rig: one backend, a link over a fake span, and the production-shaped
/// open maker (wait for a span after `after`, make `SP-program` on it).
struct Rig {
    ndi: Arc<ThreadNdi>,
    link: Arc<NdiLink<u32>>,
    afters: Arc<Mutex<Vec<Option<u64>>>>,
}

impl Rig {
    fn new() -> Self {
        Self {
            ndi: Arc::new(ThreadNdi::default()),
            link: Arc::new(NdiLink::new()),
            afters: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn follow(&self) -> SenderFollow<ThreadNdi> {
        let link = self.link.clone();
        let epoch: EpochNow = Arc::new(move || link.epoch());
        let (link, ndi, afters) = (self.link.clone(), self.ndi.clone(), self.afters.clone());
        let open: OpenSender<ThreadNdi> = Arc::new(move |after| {
            afters.lock().unwrap().push(after);
            let (epoch, _span) = link.wait_runtime(after)?;
            NdiSender::new_with_clocking(ndi.clone(), PROGRAM_NDI_NAME, false, false)
                .ok()
                .map(|s| (epoch, s))
        });
        SenderFollow::new(epoch, open)
    }
}

fn submitter() -> FrameSubmitter<ThreadNdi> {
    FrameSubmitter::detached(30, 1)
}

/// One pair on the submitter (a 2×2 NV12 black, one silent block).
fn submit_one(sub: &mut FrameSubmitter<ThreadNdi>, stamp: i64) {
    let video = SharedFrame::new(vec![16, 16, 16, 16, 128, 128]);
    let audio = [AudioFrame {
        data: vec![0.0; 4],
        channels: 2,
        sample_rate: 48_000,
        timecode_100ns: None,
    }];
    sub.submit_frame_at_boundary_owned(2, 2, 2, video, &audio, stamp, stamp, PixelFormat::Nv12);
}

/// Run passes of `step` (one per ms of real time, on the grid thread) until
/// `done` holds, bounded.
fn pass_until(
    follow: &mut SenderFollow<ThreadNdi>,
    sub: &mut FrameSubmitter<ThreadNdi>,
    mut done: impl FnMut(&FrameSubmitter<ThreadNdi>) -> bool,
) {
    let start = Instant::now();
    while !done(sub) {
        assert!(start.elapsed() < BOUND, "the follow never got there");
        follow.step(sub);
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Run `body` on a thread named like the production grid thread.
fn on_grid<T: Send + 'static>(body: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new()
        .name(GRID.into())
        .spawn(body)
        .unwrap()
        .join()
        .unwrap()
}

#[test]
fn the_first_sender_is_made_off_the_grid_once_a_span_is_published() {
    let rig = Rig::new();
    let mut follow = rig.follow();
    let (link, ndi) = (rig.link.clone(), rig.ndi.clone());
    let (follow_back, skipped, events) = on_grid(move || {
        let mut sub = submitter();
        for b in 0..20 {
            follow.step(&mut sub);
            submit_one(&mut sub, b);
        }
        assert!(!sub.is_attached(), "no span, no sender");
        let skipped = sub.skipped();
        link.publish(Arc::new(1));
        pass_until(&mut follow, &mut sub, |s| s.is_attached());
        submit_one(&mut sub, 100);
        assert_eq!(ndi.inner.video_timecodes().len(), 1, "sent once attached");
        for _ in 0..20 {
            follow.step(&mut sub);
        }
        assert!(sub.is_attached(), "a sender of the current span stays");
        assert!(follow.pending.is_none(), "no open helper while attached");
        // Read before the rig's own teardown drops the submitter here.
        (follow, skipped, ndi.events())
    });
    assert_eq!(
        skipped, 20,
        "every pair with no sender is skipped and counted"
    );
    assert_eq!(follow_back.counts(), (0, 1));
    assert_eq!(events.len(), 1);
    assert_eq!((events[0].0.as_str(), events[0].1), (OPEN_THREAD, "create"));
    assert_eq!(
        rig.afters.lock().unwrap().clone(),
        vec![None],
        "the first open takes any span"
    );
}

#[test]
fn a_moved_epoch_destroys_the_old_sender_before_the_new_one_exists_and_never_on_the_grid() {
    let rig = Rig::new();
    rig.link.publish(Arc::new(1));
    let mut follow = rig.follow();
    let (link, ndi) = (rig.link.clone(), rig.ndi.clone());
    let (follow_back, events) = on_grid(move || {
        let mut sub = submitter();
        pass_until(&mut follow, &mut sub, |s| s.is_attached());
        submit_one(&mut sub, 1);
        link.drain();
        follow.step(&mut sub);
        assert!(
            !sub.is_attached(),
            "let go at the first pass after the drain"
        );
        submit_one(&mut sub, 2);
        assert_eq!(sub.skipped(), 1);
        // The supervisor publishes only once the old span is gone, i.e. after
        // the destroy: wait for it as it does.
        let start = Instant::now();
        while !ndi.events().iter().any(|e| e.1 == "destroy") {
            assert!(
                start.elapsed() < BOUND,
                "the old sender was never destroyed"
            );
            follow.step(&mut sub);
            std::thread::sleep(Duration::from_millis(1));
        }
        link.publish(Arc::new(2));
        pass_until(&mut follow, &mut sub, |s| s.is_attached());
        submit_one(&mut sub, 3);
        // Read before the rig's own teardown drops the submitter here.
        (follow, ndi.events())
    });
    assert_eq!(follow_back.counts(), (1, 2));
    let kinds: Vec<(&str, &str)> = events.iter().map(|e| (e.0.as_str(), e.1)).collect();
    assert_eq!(
        kinds,
        vec![
            (OPEN_THREAD, "create"),
            (CLOSE_THREAD, "destroy"),
            (OPEN_THREAD, "create")
        ],
        "the old one destroyed off the grid, then the new one made, never two alive"
    );
    assert!(
        events.iter().all(|e| e.0 != GRID),
        "no create or destroy on the grid"
    );
    assert_eq!(
        rig.afters.lock().unwrap().clone(),
        vec![None, Some(1)],
        "the second open waits for a span newer than the one let go"
    );
    let tcs = rig.ndi.inner.video_timecodes();
    assert_eq!(tcs.len(), 2, "the pair while detached was never sent");
}

#[test]
fn the_grid_never_waits_for_a_span_that_is_not_there() {
    let rig = Rig::new();
    let mut follow = rig.follow();
    let (tx, rx) = mpsc::channel();
    let _grid = std::thread::Builder::new()
        .name(GRID.into())
        .spawn(move || {
            let mut sub = submitter();
            for b in 0..200 {
                follow.step(&mut sub);
                submit_one(&mut sub, b);
            }
            let _ = tx.send(sub.skipped());
        })
        .unwrap();
    assert_eq!(
        rx.recv_timeout(BOUND)
            .expect("200 passes while the open helper waits"),
        200
    );
    rig.link.stop(); // let the waiting helper end
}

#[test]
fn a_sender_made_on_a_span_already_drained_is_let_go_at_the_next_pass() {
    let ndi = Arc::new(ThreadNdi::default());
    let epoch = Arc::new(AtomicU32::new(4));
    let now = epoch.clone();
    let epoch_now: EpochNow = Arc::new(move || u64::from(now.load(Ordering::SeqCst)));
    let maker = ndi.clone();
    let open: OpenSender<ThreadNdi> = Arc::new(move |_| {
        NdiSender::new_with_clocking(maker.clone(), PROGRAM_NDI_NAME, false, false)
            .ok()
            .map(|s| (3, s))
    });
    let mut follow = SenderFollow::new(epoch_now, open);
    let mut sub = submitter();
    pass_until(&mut follow, &mut sub, |s| s.is_attached());
    follow.step(&mut sub);
    assert!(!sub.is_attached(), "made on epoch 3 while the link reads 4");
    assert_eq!(follow.counts().0, 1);
}

#[test]
fn an_open_helper_that_dies_is_started_again_after_the_retry_passes() {
    let calls = Arc::new(AtomicU32::new(0));
    let counted = calls.clone();
    let open: OpenSender<ThreadNdi> = Arc::new(move |_| -> Made<ThreadNdi> {
        counted.fetch_add(1, Ordering::SeqCst);
        panic!("the open helper dies (a test)");
    });
    let mut follow = SenderFollow::new(Arc::new(|| 1), open);
    let mut sub = submitter();
    // Until the first helper has died and been seen.
    let start = Instant::now();
    let mut passes = 0u32;
    while follow.retry_in == 0 {
        assert!(start.elapsed() < BOUND, "the dead helper was never seen");
        follow.step(&mut sub);
        passes += 1;
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    for _ in 0..OPEN_RETRY_PASSES {
        follow.step(&mut sub);
        // Time for a helper started too early to show in the count.
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "no new helper within the retry passes ({passes} passes before)"
    );
    follow.step(&mut sub);
    let start = Instant::now();
    while calls.load(Ordering::SeqCst) < 2 {
        assert!(
            start.elapsed() < BOUND,
            "no second helper after the retry passes"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn a_helper_that_reads_the_end_starts_no_other() {
    let calls = Arc::new(AtomicU32::new(0));
    let counted = calls.clone();
    let open: OpenSender<ThreadNdi> = Arc::new(move |_| {
        counted.fetch_add(1, Ordering::SeqCst);
        None
    });
    let mut follow = SenderFollow::new(Arc::new(|| 1), open);
    let mut sub = submitter();
    let start = Instant::now();
    while !follow.stopped {
        assert!(start.elapsed() < BOUND, "the end was never read");
        follow.step(&mut sub);
        std::thread::sleep(Duration::from_millis(1));
    }
    for _ in 0..(2 * OPEN_RETRY_PASSES) {
        follow.step(&mut sub);
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(follow.pending.is_none());
}

#[test]
fn detach_hands_out_the_sender_with_its_holdover_and_attach_sends_again() {
    let ndi = Arc::new(ThreadNdi::default());
    let sender = NdiSender::new_with_clocking(ndi.clone(), PROGRAM_NDI_NAME, false, false).unwrap();
    let handle = sender.handle();
    let mut sub = FrameSubmitter::new(sender, 30, 1);
    assert!(sub.is_attached());
    submit_one(&mut sub, 1);
    let sent = sub.held_frame().cloned().expect("the holdover");
    let detached = sub.detach().expect("a sender was attached");
    assert_eq!(detached.sender().handle(), handle);
    assert!(
        detached.held().is_some_and(|h| h.as_ptr() == sent.as_ptr()),
        "the holdover leaves with its sender"
    );
    assert!(sub.held_frame().is_none());
    assert!(sub.sender().is_none());
    assert!(sub.detach().is_none(), "nothing left to hand out");
    submit_one(&mut sub, 2);
    sub.flush(); // nothing to flush, no panic
    assert_eq!(sub.skipped(), 1);
    drop(detached);
    assert!(
        ndi.events()
            .iter()
            .any(|e| e.1 == "destroy" && e.2 == handle)
    );
    let again = NdiSender::new_with_clocking(ndi.clone(), PROGRAM_NDI_NAME, false, false).unwrap();
    sub.attach(again);
    submit_one(&mut sub, 3);
    assert_eq!(ndi.inner.video_timecodes().len(), 2);
    assert_eq!(sub.skipped(), 1);
}

#[test]
fn the_program_output_follows_and_reads_no_receiver_while_detached() {
    let rig = Rig::new();
    rig.ndi.inner.set_connection_count(2);
    let mut out: ProgramOutput<ThreadNdi> = ProgramOutput::fhd_detached().with_follow(rig.follow());
    assert_eq!(out.connections(), 0, "no sender, no receiver");
    assert_eq!(out.ndi_skipped(), 0);
    out.submit(ProgramJob::Standby { stamp_100ns: 1 });
    assert_eq!(out.ndi_skipped(), 1);
    rig.link.publish(Arc::new(1));
    let start = Instant::now();
    while out.connections() == 0 {
        assert!(start.elapsed() < BOUND, "the output never took its sender");
        out.follow_ndi();
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(out.connections(), 2);
    out.submit(ProgramJob::Standby { stamp_100ns: 2 });
    assert_eq!(out.ndi_skipped(), 1, "sent once attached");
}
