//! #279: NDI `SP-program` from the GPU readback, one boundary late — the
//! delay line (`program_output_ndi.rs`) over the mock NDI, with VBAN and
//! MAX's hand-off, the readback feed filled by the test (no `program-max`
//! thread: nothing takes MAX's offers). Boundary b's audio goes to VBAN at
//! b and to NDI at b + 1 with b's stamps and b's read-back picture; a
//! missing picture repeats the last one (the black before any), also for a
//! readback that stays away (#425); a fade's audio is crossfaded and its
//! picture is the compositor's; the trace names the stamp that went out.
//! (VBAN before any NDI call: `program_output_tests_order.rs`, the burn:
//! `program_output_tests_burn.rs`.)
//! Wired via `#[cfg(test)] #[path = "program_output_tests_ndi.rs"] mod tests_ndi;`.

use std::sync::Arc;
use std::time::Duration;

use sp_ndi::test_util::MockNdiBackend;
use sp_ndi::{FourCCVideoType, NdiSender};

use super::tests_order::{HookedNdi, at, interleaved, pair, samples};
use super::{MixRun, ProgramOutput};
use crate::playback::audio_out_block::ProgramBlock;
use crate::playback::fleet_shift;
use crate::playback::frame_buf::SharedFrame;
use crate::playback::ndi_feed::{black_uyva, uyva_len};
use crate::playback::program_bus::{PROGRAM_NDI_NAME, ProgramJob};
use crate::playback::program_item::ProgramItem;
use crate::playback::program_max::MaxOut;
use crate::playback::program_trace::ProgramTrace;
use crate::playback::program_transition::{MixJob, crossfade_gains};
use crate::playback::vban_out::{VbanOut, VbanTake};

/// The test program's size: 4×2 (#388: UYVA 24 bytes, stride 8; NV12 12 bytes).
const W: u32 = 4;
const H: u32 = 2;

const CREATE: &str = "send_create_with_clocking(SP-program,false,false)";
const AUDIO: &str = "send_audio(42,sr=48000,ch=2,spc=1600)";
/// #388: UYVA (the bars transparent).
const UYVA: &str = "send_video_async(42,UYVA,4x2,stride=8,30/1)";

/// The 4×2 sender with VBAN and MAX's hand-off.
struct Rig {
    backend: Arc<MockNdiBackend>,
    out: ProgramOutput<MockNdiBackend>,
    max: Arc<MaxOut>,
    vban: Arc<VbanOut>,
}

fn rig() -> Rig {
    let backend = Arc::new(MockNdiBackend::new());
    let sender = NdiSender::new_with_clocking(backend.clone(), PROGRAM_NDI_NAME, false, false)
        .expect("mock sender");
    let max = Arc::new(MaxOut::new());
    let vban = Arc::new(VbanOut::new());
    let out = ProgramOutput::new(sender, W, H)
        .with_max(max.clone())
        .with_vban(vban.clone());
    Rig {
        backend,
        out,
        max,
        vban,
    }
}

/// A whole 4×2 read-back picture (#388: UYVA), every byte `v`.
fn uyva(v: u8) -> SharedFrame {
    SharedFrame::new(vec![v; uyva_len(W, H)])
}

/// A forwarded 4×2 pair on boundary `k`: its audio `level` (+ a step, so
/// left and right differ), stamped 77 after the boundary.
fn source(k: usize, level: f32) -> ProgramJob {
    ProgramJob::Source(pair(W, at(k), at(k) + 77, samples(level, 1e-5)))
}

/// The picture NDI got last.
fn wire(rig: &Rig) -> SharedFrame {
    rig.out.wire_frame().cloned().expect("a picture went out")
}

/// The calls after the sender's creation.
fn sends(rig: &Rig) -> Vec<String> {
    rig.backend.calls()[1..].to_vec()
}

/// The next block VBAN got.
fn vban_block(rig: &Rig) -> ProgramBlock {
    match rig.vban.take_timeout(Duration::ZERO) {
        VbanTake::Block(block) => block,
        other => panic!("VBAN got no block: {other:?}"),
    }
}

#[test]
fn from_the_gpu_each_boundary_goes_out_one_boundary_late_with_its_audio_and_stamps() {
    let mut rig = rig();
    let picture = uyva(1);
    rig.max.ndi.push(at(0), picture.clone());

    rig.out.submit(source(0, 0.25));
    assert_eq!(rig.backend.calls(), [CREATE], "b0 is held: no send");
    assert_eq!(
        vban_block(&rig),
        ProgramBlock {
            due_100ns: at(0),
            samples: Some(samples(0.25, 1e-5).into()),
            substituted: false,
        },
        "VBAN has b0 at b0"
    );

    rig.out.submit(source(1, 0.5));
    assert_eq!(sends(&rig), [AUDIO, UYVA], "b0's pair, audio first, UYVA");
    assert_eq!(
        rig.backend.last_async_video_fourcc(),
        Some(FourCCVideoType::UYVA)
    );
    assert!(wire(&rig).ptr_eq(&picture), "b0's readback, no copy");
    assert_eq!(rig.backend.video_timecodes(), [at(0)], "b0's stamp");
    assert_eq!(
        rig.backend.audio_timecodes(),
        [at(0) + 77],
        "b0's audio stamp"
    );
    assert_eq!(
        interleaved(&rig.backend.last_audio_planar()),
        samples(0.25, 1e-5),
        "b0's audio, after the limiter (at rest: bit for bit)"
    );
    assert_eq!(vban_block(&rig).due_100ns, at(1), "VBAN has b1 at b1");
    let status = rig.max.ndi_status();
    assert_eq!(
        (status.delay_slots, status.fourcc, status.repeats),
        (1, "UYVA", 0),
        "{status:?}"
    );
}

#[test]
fn a_missing_picture_repeats_the_last_one_and_the_black_before_any() {
    let mut rig = rig();
    let p1 = uyva(1);
    // Fresh for b0, but nothing of b0 itself.
    rig.max.ndi.push(at(1), p1.clone());
    rig.out.submit(source(0, 0.25));
    rig.out.submit(source(1, 0.25));
    let black = wire(&rig);
    assert_eq!(
        black[..],
        black_uyva(W, H)[..],
        "b0's picture never came: the constant black"
    );
    assert_eq!(rig.max.ndi_status().repeats, 1);

    rig.out.submit(source(2, 0.25));
    assert!(wire(&rig).ptr_eq(&p1), "b1's own readback");
    assert_eq!(rig.max.ndi_status().repeats, 1, "not a repeat");

    rig.out.submit(source(3, 0.25));
    assert!(wire(&rig).ptr_eq(&p1), "b2's never came: b1's again");
    assert_eq!(rig.max.ndi_status().repeats, 2);

    // A picture short of whole UYVA is never sent.
    rig.max.ndi.push(at(3), SharedFrame::new(vec![9; 15]));
    rig.out.submit(source(4, 0.25));
    assert!(wire(&rig).ptr_eq(&p1), "not whole: b1's again");
    assert_eq!(rig.max.ndi_status().repeats, 3);
    // An exactly whole one is.
    let p4 = uyva(4);
    rig.max.ndi.push(at(4), p4.clone());
    rig.out.submit(source(5, 0.25));
    assert!(wire(&rig).ptr_eq(&p4));
    assert_eq!(rig.max.ndi_status().repeats, 3);
    assert_eq!(
        rig.backend.video_timecodes(),
        [at(0), at(1), at(2), at(3), at(4)],
        "every boundary went out once, one late"
    );
}

/// A fade boundary: its audio crossfaded, its picture the compositor's,
/// counted in the run of mixed boundaries when it goes out.
#[test]
fn a_fade_crossfades_its_audio_and_sends_the_compositor_s_picture() {
    let mut rig = rig();
    let mix = |k: usize, slot: u32| {
        ProgramJob::Mix(MixJob {
            stamp_100ns: at(k),
            from: Some(pair(8, at(k), at(k) + 11, samples(0.25, 0.0))),
            to: Some(pair(W, at(k), at(k) + 22, samples(0.5, 0.0))),
            slot,
            n_slots: 9,
        })
    };
    let p0 = uyva(1);
    rig.max.ndi.push(at(0), p0.clone());
    rig.out.submit(mix(0, 4));
    rig.out.submit(mix(1, 5));
    assert!(
        wire(&rig).ptr_eq(&p0),
        "the compositor's fade, as read back"
    );
    let vban = vban_block(&rig);
    assert_eq!(vban.due_100ns, at(0));
    let block = vban.samples.expect("the crossfaded block");
    let (g_from, g_to) = crossfade_gains(4 * 1600, 9 * 1600);
    assert_eq!(block[0], g_from * 0.25 + g_to * 0.5, "slot 4 of 9");
    assert_eq!(
        interleaved(&rig.backend.last_audio_planar())[..],
        block[..],
        "NDI carries VBAN's crossfaded block, one boundary late"
    );
    assert_eq!(
        (rig.backend.video_timecodes(), rig.backend.audio_timecodes()),
        (vec![at(0)], vec![at(0)]),
        "the program's own block, stamped on its boundary"
    );
    assert_eq!(rig.out.mix_run.boundaries, 1, "one mixed boundary went out");
    rig.out.submit(ProgramJob::Standby { stamp_100ns: at(2) });
    assert_eq!(rig.out.mix_run, MixRun::default(), "the run ended with b1");
    assert_eq!(rig.backend.video_timecodes(), [at(0), at(1)]);
}

/// #407: the held pair's readback goes out as UYVY while
/// the alpha switch is off: the same buffer (its first plane), no copy;
/// switched on again, UYVA.
#[test]
fn with_the_alpha_off_the_readback_goes_out_as_uyva() {
    let mut rig = rig();
    let item = Arc::new(ProgramItem::default());
    item.set_ndi_alpha(false);
    rig.out = rig.out.with_item(item.clone());
    let picture = uyva(1);
    rig.max.ndi.push(at(0), picture.clone());
    rig.out.submit(source(0, 0.25));
    rig.out.submit(source(1, 0.5));
    assert_eq!(
        sends(&rig),
        [AUDIO, "send_video_async(42,UYVY,4x2,stride=8,30/1)"],
        "b0's pair as UYVY"
    );
    assert!(wire(&rig).ptr_eq(&picture), "b0's readback itself");
    item.set_ndi_alpha(true);
    rig.max.ndi.push(at(1), uyva(2));
    rig.out.submit(source(2, 0.5));
    assert_eq!(
        rig.backend.last_async_video_fourcc(),
        Some(FourCCVideoType::UYVA)
    );
}

#[test]
fn the_trace_names_the_stamp_that_went_out() {
    let mut rig = rig();
    let trace = Arc::new(ProgramTrace::with_capacity(8));
    rig.out = rig.out.with_trace(&trace);
    rig.max.ndi.push(at(0), uyva(1));
    rig.out.submit(source(0, 0.25));
    rig.out.submit(source(1, 0.25));
    let k = fleet_shift::global().slots();
    let records = trace.records_from(0);
    assert_eq!(
        records
            .iter()
            .map(|r| (r.stamp_100ns, r.wire_100ns))
            .collect::<Vec<_>>(),
        [
            (at(0), fleet_shift::wire_stamp_100ns(at(0), k)),
            (at(1), fleet_shift::wire_stamp_100ns(at(0), k)),
        ],
        "b0 sent nothing (its own stamp), b1 sent b0's"
    );
}

/// A forwarded pair on boundary `k` whose picture is on the graphics card.
fn on_the_card(ring: &sp_gpu::FakeRing, k: usize) -> ProgramJob {
    let ProgramJob::Source(mut job) = source(k, 0.25) else {
        unreachable!("a source's pair");
    };
    let frame = ring.frame(W, H, Duration::ZERO).expect("a free slot");
    job.video = crate::playback::picture::Picture::Gpu(frame);
    ProgramJob::Source(job)
}

/// #425: the readback stops for longer than 30 boundaries, with a picture on
/// the card or in RAM alike: NDI stands on the last picture, never on black,
/// every boundary's audio still goes out, and the first new picture is shown
/// at once.
#[test]
fn a_readback_that_stays_away_leaves_the_last_picture_standing() {
    let ring = sp_gpu::FakeRing::new(8);
    let in_ram: &dyn Fn(usize) -> ProgramJob = &|k| source(k, 0.25);
    let on_card: &dyn Fn(usize) -> ProgramJob = &|k| on_the_card(&ring, k);
    for job in [in_ram, on_card] {
        let mut rig = rig();
        let (p0, p40) = (uyva(1), uyva(2));
        rig.max.ndi.push(at(0), p0.clone());
        rig.out.submit(job(0));
        for k in 1..=40 {
            rig.out.submit(job(k));
            assert!(wire(&rig).ptr_eq(&p0), "b{k}: the last picture stands");
            assert_eq!(rig.max.ndi_status().stale, k > 30, "b{k}");
        }
        rig.max.ndi.push(at(40), p40.clone());
        rig.out.submit(job(41));
        assert!(wire(&rig).ptr_eq(&p40), "at once on the first new one");
        let status = rig.max.ndi_status();
        assert_eq!((status.stale, status.repeats), (false, 39), "{status:?}");
        assert_eq!(
            rig.backend.video_timecodes(),
            (0..=40).map(at).collect::<Vec<_>>()
        );
        assert_eq!(
            rig.backend.audio_timecodes(),
            (0..=40).map(|k| at(k) + 77).collect::<Vec<_>>(),
            "no audio block lost"
        );
    }
}

/// #425: the time of the library's two calls, one apart from the other.
#[test]
fn each_call_s_time_is_kept_until_it_is_taken() {
    let held = Duration::from_millis(20);
    let backend = Arc::new(HookedNdi {
        inner: MockNdiBackend::new(),
        on_audio: Box::new(move |_: &MockNdiBackend| std::thread::sleep(held)),
    });
    let sender = NdiSender::new_with_clocking(backend, "x", false, false).expect("mock sender");
    let mut out = crate::playback::submitter::FrameSubmitter::new(sender, 30, 1);
    assert_eq!(
        out.take_calls(),
        crate::playback::submitter::NdiCalls::default()
    );
    let block = sp_ndi::AudioFrame {
        data: vec![0.0; 8],
        channels: 2,
        sample_rate: 48_000,
        timecode_100ns: None,
    };
    let picture = [0u8; 12];
    for _ in 0..2 {
        out.submit_frame_at_boundary(4, 2, 4, &picture, std::slice::from_ref(&block), 0, 0);
    }
    let calls = out.take_calls();
    assert!(calls.audio >= held * 2, "{calls:?}");
    assert!(calls.video > Duration::ZERO, "{calls:?}");
    assert_eq!(
        out.take_calls(),
        crate::playback::submitter::NdiCalls::default()
    );
}
