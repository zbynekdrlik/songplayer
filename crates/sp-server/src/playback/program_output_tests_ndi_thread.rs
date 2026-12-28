//! #279: NDI `SP-program` with the `program-max` thread in the loop (the
//! worker on the fake GPU, sharing the sender's hand-off): each boundary
//! goes out with the picture the thread read back for it, whatever MAX's
//! switch says, and the lines a standing picture logs (#425).
//!
//! Wired via `#[cfg(test)] #[path = "program_output_tests_ndi_thread.rs"] mod
//! tests_ndi_thread;`.

use std::sync::Arc;
use std::time::Instant;

use sp_ndi::NdiSender;
use sp_ndi::test_util::MockNdiBackend;

use super::ProgramOutput;
use super::tests_order::{at, pair, samples};
use crate::playback::frame_buf::SharedFrame;
use crate::playback::program_bus::{PROGRAM_NDI_NAME, ProgramJob};
use crate::playback::program_max::MaxOut;
use crate::playback::program_max_worker::MaxWorker;
use crate::playback::program_max_worker::tests::{
    FAKE_UYVY_BYTES, FakeGpu, fake_uyvy, picture, plain,
};
use crate::test_log::{Captured, capturing};

/// The program's size: 2×2, so a whole UYVA picture (#388) is exactly the fake
/// GPU's 12-byte readback.
const W: u32 = 2;
const H: u32 = 2;
const _: () = assert!((W * 3 * H) as usize == FAKE_UYVY_BYTES);

/// The 2×2 `SP-program` sender with MAX's hand-off, MAX on or off.
fn output(
    max_on: bool,
) -> (
    Arc<MockNdiBackend>,
    ProgramOutput<MockNdiBackend>,
    Arc<MaxOut>,
) {
    let backend = Arc::new(MockNdiBackend::new());
    let sender = NdiSender::new_with_clocking(backend.clone(), PROGRAM_NDI_NAME, false, false)
        .expect("mock sender");
    let max = Arc::new(MaxOut::new());
    max.set_enabled(max_on);
    let out = ProgramOutput::new(sender, W, H).with_max(max.clone());
    (backend, out, max)
}

/// A forwarded 2×2 pair on boundary `k`.
fn source(k: usize) -> ProgramJob {
    ProgramJob::Source(pair(W, at(k), at(k) + 77, samples(0.25, 1e-5)))
}

/// The thread composes and reads back each boundary before the sender serves
/// the next: every pair goes out with its own readback, no repeat, MAX on or
/// off.
#[test]
fn every_boundary_goes_out_with_the_picture_the_thread_read_back() {
    for max_on in [true, false] {
        let (backend, mut out, max) = output(max_on);
        let gpu = FakeGpu::default();
        let mut worker = MaxWorker::new(&max, gpu.clone());
        let a = picture(4, 2);
        let t0 = Instant::now();
        for k in 0..4 {
            out.submit(source(k));
            if k > 0 {
                let wire = out.wire_frame().expect("a picture went out");
                assert_eq!(wire[..], fake_uyvy(k as u32)[..], "boundary {}", k - 1);
            }
            worker.serve(&plain(at(k), &a), t0);
        }
        assert_eq!(backend.video_timecodes(), [at(0), at(1), at(2)]);
        assert_eq!(max.ndi_status().repeats, 0, "MAX on: {max_on}");
    }
}

/// A picture that stands for more than 30 boundaries is ONE WARN, its end an
/// INFO, each at most once per 5 s of the timeline (150 grid slots). The
/// readback stops after 199 (stale at 230) and is back from 230.
#[test]
fn a_standing_picture_is_a_warn_and_its_end_an_info() {
    let cap = Captured::default();
    let max = tracing::subscriber::with_default(capturing(&cap), || {
        let (_backend, mut out, max) = output(false);
        let read = SharedFrame::new(fake_uyvy(1));
        for k in 0..200 {
            max.ndi.push(at(k), read.clone());
            out.submit(source(k));
        }
        for k in 200..=230 {
            out.submit(source(k));
            assert_eq!(max.ndi.stale(), k == 230, "boundary {k}");
        }
        for k in 231..=400 {
            max.ndi.push(at(k), read.clone());
            out.submit(source(k));
        }
        max
    });
    let status = max.ndi_status();
    // Boundaries 200..=230 went out with 199's picture.
    assert_eq!((status.stale, status.repeats), (false, 31), "{status:?}");
    let stands = cap.lines_with("stands on its last one");
    assert_eq!(stands.len(), 1, "{stands:?}");
    assert!(stands[0].contains(" WARN "), "{stands:?}");
    let back = cap.lines_with("no longer stands");
    assert_eq!(back.len(), 1, "{back:?}");
    assert!(back[0].contains(" INFO "), "{back:?}");
}
