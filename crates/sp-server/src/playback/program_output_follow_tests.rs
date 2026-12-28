//! #357: `SP-program`'s sender follows the NDI runtime span. The grid thread
//! (here a thread named `program-output`) never creates or destroys a
//! sender and never waits for one; an old sender is destroyed before its
//! successor exists (the backend refuses a second live sender of one name,
//! #60's trap); every pair submitted meanwhile is skipped and counted.
//!
//! The span is a real `NdiLink` over a fake runtime (`u32`): the tests
//! drain and publish it as the supervisor does.

use std::collections::HashMap;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sp_ndi::test_util::MockNdiBackend;
use sp_ndi::{AudioFrame, FourCCVideoType, NdiBackend, NdiError, NdiSender, PixelFormat};

use super::{CLOSE_THREAD, OPEN_THREAD, SenderFollow};
use crate::playback::frame_buf::SharedFrame;
use crate::playback::ndi_runtime::follow::{EpochNow, Open, SpanFollow};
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
        let open: Open<NdiSender<ThreadNdi>> = Arc::new(move |after| {
            afters.lock().unwrap().push(after);
            let (epoch, _span) = link.wait_runtime(after)?;
            NdiSender::new_with_clocking(ndi.clone(), PROGRAM_NDI_NAME, false, false)
                .ok()
                .map(|s| (epoch, s))
        });
        SpanFollow::new(epoch, open, OPEN_THREAD)
    }
}

/// Pass until `done` holds (the loop's follow, 1 ms apart), bounded.
fn pass_until(
    out: &mut ProgramOutput<ThreadNdi>,
    mut done: impl FnMut(&ProgramOutput<ThreadNdi>) -> bool,
) {
    let start = Instant::now();
    while !done(out) {
        assert!(start.elapsed() < BOUND, "the follow never got there");
        out.follow_ndi();
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn attached(out: &ProgramOutput<ThreadNdi>) -> bool {
    out.submitter.is_attached()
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

/// Every create and destroy on the rig's backend.
type Events = Vec<(String, &'static str, usize)>;

#[test]
fn the_first_sender_is_made_off_the_grid_once_a_span_is_published() {
    let rig = Rig::new();
    let (follow, ndi, link) = (rig.follow(), rig.ndi.clone(), rig.link.clone());
    let (skipped, counts, events): (u64, (u64, u64), Events) = on_grid(move || {
        let mut out = ProgramOutput::fhd_detached().with_follow(follow);
        for b in 0..5 {
            out.follow_ndi();
            out.submit(ProgramJob::Standby { stamp_100ns: b });
        }
        assert!(!attached(&out), "no span, no sender");
        // The last pair is held for the next boundary's submit (#279).
        let skipped = out.ndi_skipped();
        link.publish(Arc::new(1));
        pass_until(&mut out, attached);
        out.submit(ProgramJob::Standby { stamp_100ns: 10 });
        assert_eq!(ndi.inner.video_timecodes().len(), 1, "sent once attached");
        for _ in 0..20 {
            out.follow_ndi();
        }
        assert!(attached(&out), "a sender of the current span stays");
        // Read before the rig's own teardown drops the output here.
        let counts = out.follow.as_ref().map(SpanFollow::counts);
        (skipped, counts.unwrap(), ndi.events())
    });
    assert_eq!(
        skipped, 4,
        "every pair due with no sender is skipped and counted"
    );
    assert_eq!(counts, (0, 1));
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
    let (follow, ndi, link) = (rig.follow(), rig.ndi.clone(), rig.link.clone());
    let (counts, events, sent): ((u64, u64), Events, usize) = on_grid(move || {
        let mut out = ProgramOutput::fhd_detached().with_follow(follow);
        pass_until(&mut out, attached);
        // Each pair goes out in the next one's submit (#279).
        out.submit(ProgramJob::Standby { stamp_100ns: 1 });
        out.submit(ProgramJob::Standby { stamp_100ns: 2 });
        link.drain();
        out.follow_ndi();
        assert!(!attached(&out), "let go at the first pass after the drain");
        out.submit(ProgramJob::Standby { stamp_100ns: 3 });
        assert_eq!(out.ndi_skipped(), 1);
        // The supervisor publishes only once the old span is gone, i.e.
        // after the destroy: wait for it as it does.
        let start = Instant::now();
        while !ndi.events().iter().any(|e| e.1 == "destroy") {
            assert!(
                start.elapsed() < BOUND,
                "the old sender was never destroyed"
            );
            out.follow_ndi();
            std::thread::sleep(Duration::from_millis(1));
        }
        link.publish(Arc::new(2));
        pass_until(&mut out, attached);
        out.submit(ProgramJob::Standby { stamp_100ns: 4 });
        // Read before the rig's own teardown drops the output here.
        let counts = out.follow.as_ref().map(SpanFollow::counts);
        (
            counts.unwrap(),
            ndi.events(),
            ndi.inner.video_timecodes().len(),
        )
    });
    assert_eq!(counts, (1, 2));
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
    assert_eq!(
        rig.afters.lock().unwrap().clone(),
        vec![None, Some(1)],
        "the second open waits for a span newer than the one let go"
    );
    assert_eq!(sent, 2, "the pair due while detached was never sent");
}

#[test]
fn the_grid_never_waits_for_a_span_that_is_not_there() {
    let rig = Rig::new();
    let follow = rig.follow();
    let (tx, rx) = mpsc::channel();
    let _grid = std::thread::Builder::new()
        .name(GRID.into())
        .spawn(move || {
            let mut out = ProgramOutput::fhd_detached().with_follow(follow);
            for _ in 0..200 {
                out.follow_ndi();
            }
            let _ = tx.send(attached(&out));
        })
        .unwrap();
    let got = rx.recv_timeout(BOUND);
    assert_eq!(got, Ok(false), "200 passes while the open helper waits");
    rig.link.stop(); // let the waiting helper end
}

#[test]
fn an_output_with_no_follow_keeps_its_sender() {
    let ndi = Arc::new(ThreadNdi::default());
    let sender = NdiSender::new_with_clocking(ndi.clone(), PROGRAM_NDI_NAME, false, false).unwrap();
    let mut out = ProgramOutput::new(sender, 2, 2);
    for _ in 0..5 {
        out.follow_ndi();
    }
    assert!(attached(&out));
    assert_eq!(ndi.events().len(), 1, "created once, never destroyed");
}

/// One pair on a submitter (a 2×2 NV12 black, one silent block).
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
fn the_program_output_reads_no_receiver_while_detached() {
    let rig = Rig::new();
    rig.ndi.inner.set_connection_count(2);
    let mut out = ProgramOutput::fhd_detached().with_follow(rig.follow());
    assert_eq!(out.connections(), 0, "no sender, no receiver");
    assert_eq!(out.ndi_skipped(), 0);
    out.submit(ProgramJob::Standby { stamp_100ns: 1 });
    out.submit(ProgramJob::Standby { stamp_100ns: 2 });
    assert_eq!(out.ndi_skipped(), 1, "pair 1, due with pair 2's submit");
    rig.link.publish(Arc::new(1));
    pass_until(&mut out, |o| o.connections() != 0);
    assert_eq!(out.connections(), 2);
    out.submit(ProgramJob::Standby { stamp_100ns: 3 });
    assert_eq!(out.ndi_skipped(), 1, "sent once attached");
}

/// #405: one boundary served by the sender thread's loop, with or without a
/// sender: the bus's `(last_stamp, last_wire_stamp)`.
fn stamps_of_one_boundary(mut out: ProgramOutput<ThreadNdi>) -> (i64, i64) {
    use crate::playback::program_bus::ProgramBus;
    use crate::playback::program_output::run_program_loop;
    use crate::playback::wallclock::WallClock;
    let at = sp_core::genlock::floor_boundary_100ns(17_900_000_000_000_000, 30);
    let (mut wall, _clock) = WallClock::settable(at + 10_000);
    let bus = Arc::new(ProgramBus::new());
    let thread = {
        let bus = bus.clone();
        std::thread::spawn(move || run_program_loop(&mut out, &bus, &mut wall))
    };
    let start = Instant::now();
    while bus.status().health.submitted < 1 && start.elapsed() < BOUND {
        std::thread::yield_now();
    }
    bus.stop();
    thread.join().unwrap();
    let health = bus.status().health;
    assert_eq!(health.submitted, 1);
    (health.last_stamp_100ns, health.last_wire_stamp_100ns)
}

#[test]
fn a_boundary_served_with_no_sender_never_moves_the_wire_stamp() {
    let (served, wire) = stamps_of_one_boundary(ProgramOutput::fhd_detached());
    assert_ne!(served, 0, "it was served");
    assert_eq!(wire, 0, "nothing went out");
    let ndi = Arc::new(ThreadNdi::default());
    let sender = NdiSender::new_with_clocking(ndi, PROGRAM_NDI_NAME, false, false).unwrap();
    let (served, wire) = stamps_of_one_boundary(ProgramOutput::fhd(sender));
    assert_ne!(served, 0);
    assert_eq!(wire, served);
}
