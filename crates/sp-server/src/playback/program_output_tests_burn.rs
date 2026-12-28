//! #228: the 911014 burn and the item on air, on the PRODUCTION size
//! (`ProgramOutput::fhd`) over the mock NDI backend. #279: the picture of a
//! boundary is its readback from the graphics card (the test pushes it), sent
//! in the serve of the boundary after it. With the switch off the wire
//! picture is that readback itself; on, a boundary that shows a frame of the
//! item carries the burn of that frame, painted into a copy, with the frame
//! and the wire stamp of its OWN boundary, and every other boundary goes out
//! as it
//! was. The item record follows every served boundary. Wired via
//! `#[cfg(test)] #[path = "program_output_tests_burn.rs"] mod tests_burn;`.

use std::sync::Arc;

use sp_core::genlock::{GENLOCK_GRID_FPS, floor_boundary_100ns, strict_next_boundary_100ns};
use sp_ndi::test_util::MockNdiBackend;
use sp_ndi::{AudioFrame, FourCCVideoType, NdiSender};

use super::ProgramOutput;
use crate::playback::fleet_shift;
use crate::playback::frame_buf::SharedFrame;
use crate::playback::program_burn;
use crate::playback::program_bus::{PROGRAM_NDI_NAME, ProgramJob};
use crate::playback::program_item::{ItemStatus, ProgramItem};
use crate::playback::program_transition::MixJob;
use crate::playback::submit_handoff::SubmitJob;

const W: u32 = 1920;
const H: u32 = 1080;
/// 2026-09 in 100 ns since the epoch.
const T0: i64 = 17_900_000_000_000_000;
/// The test item's playlist and video.
const PID: i64 = 5;
const VIDEO: i64 = 42;

/// The FHD output with an item record whose `PID` plays `VIDEO` from 0.
fn rig() -> (
    Arc<MockNdiBackend>,
    ProgramOutput<MockNdiBackend>,
    Arc<ProgramItem>,
) {
    let backend = Arc::new(MockNdiBackend::new());
    let sender = NdiSender::new_with_clocking(backend.clone(), PROGRAM_NDI_NAME, false, false)
        .expect("mock sender");
    let item = Arc::new(ProgramItem::default());
    item.mark(PID, VIDEO, 0);
    let out = ProgramOutput::fhd(sender).with_item(item.clone());
    (backend, out, item)
}

/// The `k`-th boundary after `T0`.
fn boundary(k: u32) -> i64 {
    let mut stamp = floor_boundary_100ns(T0, GENLOCK_GRID_FPS);
    for _ in 0..k {
        stamp = strict_next_boundary_100ns(stamp, GENLOCK_GRID_FPS);
    }
    stamp
}

/// A 1920×1080 UYVA readback of luma `y` (chroma 128) and alpha `alpha`.
fn read_back(y: u8, alpha: u8) -> SharedFrame {
    let pixels = (W * H) as usize;
    let mut data = [128, y].repeat(pixels);
    data.resize(pixels * 3, alpha);
    SharedFrame::new(data)
}

/// A pair on boundary `k`, its frame at `media_pts_100ns`.
fn pair(k: u32, media_pts_100ns: Option<i64>) -> SubmitJob {
    SubmitJob {
        width: 4,
        height: 2,
        stride: 4,
        video: SharedFrame::new(vec![90; 12]).into(),
        audio: vec![AudioFrame {
            data: vec![0.25; 3200],
            channels: 2,
            sample_rate: 48_000,
            timecode_100ns: None,
        }],
        video_tc_100ns: boundary(k),
        audio_tc_100ns: boundary(k),
        live: media_pts_100ns.is_some(),
        media_pts_100ns,
        blend: None,
    }
}

/// The picture the sender put on the wire last (the async holdover).
fn wire(out: &ProgramOutput<MockNdiBackend>) -> SharedFrame {
    out.submitter
        .held_frame()
        .cloned()
        .expect("a picture was sent")
}

/// Serve `job` of boundary `k` with the readback `picture`, then the standby
/// of boundary `k + 1`; what NDI got of boundary `k`.
fn sent(
    out: &mut ProgramOutput<MockNdiBackend>,
    job: ProgramJob,
    k: u32,
    picture: &SharedFrame,
) -> SharedFrame {
    out.max.ndi.push(boundary(k), picture.clone());
    out.serve(job, Some(PID), || 0);
    let next = boundary(k + 1);
    out.serve(ProgramJob::Standby { stamp_100ns: next }, Some(PID), || 0);
    wire(out)
}

/// The burn of item frame `frame` on boundary `k`, painted on the readback
/// `picture` (#388: UYVA, its square opaque).
fn expected_burn(picture: &[u8], frame: u32, k: u32) -> SharedFrame {
    let gen_ts_ns = fleet_shift::wire_100ns(boundary(k)) * 100;
    program_burn::burned_uyva(picture, W, H, frame, gen_ts_ns).expect("room on the FHD picture")
}

#[test]
fn with_the_burn_off_the_readback_goes_out_as_it_is() {
    let (_backend, mut out, item) = rig();
    let picture = read_back(255, 255);
    let job = ProgramJob::Source(pair(0, Some(0)));
    assert!(sent(&mut out, job, 0, &picture).ptr_eq(&picture), "no burn");
    assert_eq!(item.burned(), 0);
}

#[test]
fn with_the_burn_on_an_item_frame_carries_its_burn_in_a_copy() {
    let (_backend, mut out, item) = rig();
    item.set_burn(true);
    // Alpha 0 (a bar's): the burn is opaque all the same.
    let picture = read_back(255, 0);
    let before = picture.to_vec();
    let job = ProgramJob::Source(pair(1, Some(330_000)));
    let burned = sent(&mut out, job, 1, &picture);
    assert!(picture[..] == before[..], "the readback is untouched");
    assert!(
        burned[..] == expected_burn(&before, 1, 1)[..],
        "frame 1's burn, on boundary 1's wire stamp"
    );
    assert_eq!(item.burned(), 1);
    // Off again: the next frame goes out as it is.
    item.set_burn(false);
    let job = ProgramJob::Source(pair(3, Some(660_000)));
    assert!(sent(&mut out, job, 3, &picture).ptr_eq(&picture));
    assert_eq!(item.burned(), 1);
}

/// The program's standby and a standby pair of the source (a fill, a paused
/// picture, the pre-roll) show no item frame: no burn.
#[test]
fn a_boundary_with_no_item_frame_carries_no_burn() {
    let (_backend, mut out, item) = rig();
    item.set_burn(true);
    let picture = read_back(255, 255);
    let job = ProgramJob::Source(pair(0, None));
    assert!(
        sent(&mut out, job, 0, &picture).ptr_eq(&picture),
        "a standby pair as it came"
    );
    let job = ProgramJob::Standby {
        stamp_100ns: boundary(2),
    };
    assert!(sent(&mut out, job, 2, &picture).ptr_eq(&picture));
    assert_eq!(item.burned(), 0);
}

/// A fade burns the incoming side's frame onto the fade's picture.
#[test]
fn a_fade_carries_the_burn_of_its_incoming_item_frame() {
    let (_backend, mut out, item) = rig();
    item.set_burn(true);
    let picture = read_back(120, 255);
    let mix = MixJob {
        stamp_100ns: boundary(3),
        from: Some(pair(3, Some(9_990_000))),
        to: Some(pair(3, Some(660_000))),
        slot: 4,
        n_slots: 9,
    };
    assert!(
        sent(&mut out, ProgramJob::Mix(mix), 3, &picture)[..] == expected_burn(&picture, 2, 3)[..],
        "frame 2 (66 ms)"
    );
    assert_eq!(item.burned(), 1);
}

/// The item on the wire, as the API reads it: published on every boundary,
/// ended by a boundary of another source.
#[test]
fn every_served_boundary_publishes_the_item_on_the_wire() {
    let (_backend, mut out, item) = rig();
    out.serve(ProgramJob::Source(pair(1, Some(330_000))), Some(PID), || 0);
    let wire_1 = fleet_shift::wire_100ns(boundary(1));
    assert_eq!(
        item.on_air(),
        Some(ItemStatus {
            playlist_id: PID,
            video_id: VIDEO,
            started_at_utc_ns: (wire_1 - 330_000) * 100,
            position_ms: 33,
            frame: 1,
            frame_utc_ns: wire_1 * 100,
        })
    );
    out.serve(
        ProgramJob::Standby {
            stamp_100ns: boundary(2),
        },
        Some(-2),
        || 0,
    );
    assert_eq!(item.on_air(), None, "Blank on program: no item");
}

/// #407: with the alpha switch off the readback goes out as UYVY, the same
/// UYVA buffer (NDI reads its first plane), the black before any picture too;
/// switched on again, UYVA.
#[test]
fn with_the_alpha_off_the_readback_goes_out_as_uyvy() {
    let (backend, mut out, item) = rig();
    item.set_ndi_alpha(false);
    let standby = |k| ProgramJob::Standby {
        stamp_100ns: boundary(k),
    };
    out.serve(standby(0), Some(PID), || 0);
    out.serve(standby(1), Some(PID), || 0);
    assert_eq!(
        backend.last_async_video_fourcc(),
        Some(FourCCVideoType::UYVY),
        "the black"
    );
    let picture = read_back(200, 255);
    let job = ProgramJob::Source(pair(2, Some(660_000)));
    assert!(
        sent(&mut out, job, 2, &picture).ptr_eq(&picture),
        "the same UYVA buffer, its alpha plane unread"
    );
    assert_eq!(
        backend.last_async_video_fourcc(),
        Some(FourCCVideoType::UYVY)
    );
    item.set_ndi_alpha(true);
    sent(&mut out, standby(4), 4, &picture);
    assert_eq!(
        backend.last_async_video_fourcc(),
        Some(FourCCVideoType::UYVA)
    );
}
