//! #223 S3b: the hardware decode decisions (`hw_decode.rs`), on Linux.
//! Wired via `#[cfg(test)] #[path = "hw_decode_tests.rs"] mod tests;`.

use super::{
    D3D11_BIND_DECODER, DecodeMode, DecodePath, FallbackGate, FallbackStage, HwCounters,
    HwDecodeStats, HwFallback, OnDecodeError, PathNote, PathTracker, Resume, hw_counters,
    on_decode_error, visible_size,
};
use crate::error::DecoderError;

// ---------------------------------------------------------------------------
// Mode and path
// ---------------------------------------------------------------------------

/// #279 P3a review round 1: GPU-resident modes compare by their producer
/// (on Windows, where one can be made: WARP producers).
#[cfg(windows)]
#[test]
fn gpu_resident_modes_compare_by_their_producer() {
    use std::sync::Arc;
    let a = Arc::new(sp_gpu::ProducerGpu::new_warp().expect("a WARP producer"));
    let b = Arc::new(sp_gpu::ProducerGpu::new_warp().expect("another"));
    let on_a = DecodeMode::GpuResident(Arc::clone(&a));
    assert_eq!(
        on_a,
        DecodeMode::GpuResident(Arc::clone(&a)),
        "the same producer"
    );
    assert_ne!(on_a, DecodeMode::GpuResident(b), "another producer");
    assert_ne!(on_a, DecodeMode::Software);
    assert_ne!(DecodeMode::Software, on_a);
    assert_eq!(on_a.as_str(), "gpu_resident");
}

#[test]
fn the_default_mode_is_software() {
    assert_eq!(DecodeMode::default(), DecodeMode::Software);
    assert_eq!(DecodeMode::Software.as_str(), "software");
}

#[test]
fn only_a_decoder_textures_picture_came_out_of_the_gpu_decoder() {
    assert_eq!(D3D11_BIND_DECODER, 0x200, "d3d11.h");
    // A DXVA decoder's output texture array: BIND_DECODER, maybe more.
    assert_eq!(DecodePath::of_picture(Some(0x200)), DecodePath::Hardware);
    assert_eq!(
        DecodePath::of_picture(Some(0x200 | 0x8)),
        DecodePath::Hardware,
        "BIND_DECODER | BIND_SHADER_RESOURCE"
    );
    // A software decoder's upload into a texture, and system memory.
    assert_eq!(DecodePath::of_picture(Some(0x8)), DecodePath::Software);
    assert_eq!(DecodePath::of_picture(Some(0)), DecodePath::Software);
    assert_eq!(DecodePath::of_picture(None), DecodePath::Software);
    assert_eq!(DecodePath::Hardware.as_str(), "hardware");
    assert_eq!(DecodePath::Software.as_str(), "software");
}

#[test]
fn a_fallback_names_its_stage_and_reason() {
    assert_eq!(FallbackStage::Open.as_str(), "open");
    assert_eq!(FallbackStage::MidStream.as_str(), "mid-stream");
    let fallback = HwFallback {
        stage: FallbackStage::MidStream,
        reason: "Sample read failed: device removed".to_string(),
    };
    assert_eq!(
        fallback.describe(),
        "mid-stream: Sample read failed: device removed"
    );
}

// ---------------------------------------------------------------------------
// A decode error
// ---------------------------------------------------------------------------

#[test]
fn a_decode_error_on_the_d3d_path_reopens_in_software() {
    for error in [
        DecoderError::ReadSample("device removed".into()),
        DecoderError::BufferLock("GPU ring: the ring is dead".into()),
        DecoderError::Decode("bad bitstream".into()),
    ] {
        assert_eq!(
            on_decode_error(true, &error),
            OnDecodeError::ReopenSoftware,
            "{error}"
        );
    }
}

#[test]
fn a_reader_that_may_not_fall_back_hands_the_error_over() {
    // Software from the start, or already fallen back once.
    let error = DecoderError::ReadSample("device removed".into());
    assert_eq!(on_decode_error(false, &error), OnDecodeError::Propagate);
}

#[test]
fn a_gate_reopens_once_and_only_when_armed() {
    let error = DecoderError::ReadSample("device removed".into());
    // A software reader's gate is never armed.
    let mut software = FallbackGate::default();
    assert_eq!(software.on_error(&error), OnDecodeError::Propagate);
    // A reader on the D3D path: the first error reopens, the next one (now
    // in software) goes to the caller.
    let mut gate = FallbackGate::default();
    gate.arm();
    assert_eq!(gate.on_error(&error), OnDecodeError::ReopenSoftware);
    assert_eq!(gate.on_error(&error), OnDecodeError::Propagate);
}

#[test]
fn an_out_of_memory_leaves_the_gates_allowance() {
    let mut gate = FallbackGate::default();
    gate.arm();
    let oom = DecoderError::FrameAlloc(12_441_600);
    assert_eq!(gate.on_error(&oom), OnDecodeError::Propagate);
    let error = DecoderError::ReadSample("device removed".into());
    assert_eq!(
        gate.on_error(&error),
        OnDecodeError::ReopenSoftware,
        "the allowance is still there"
    );
}

#[test]
fn the_first_picture_on_the_d3d_path_is_noted_once() {
    let mut on_gpu = PathTracker::default();
    assert_eq!(on_gpu.last(), None);
    assert_eq!(on_gpu.observe(DecodePath::Hardware, true), PathNote::First);
    assert_eq!(
        on_gpu.observe(DecodePath::Hardware, true),
        PathNote::Nothing
    );
    assert_eq!(on_gpu.last(), Some(DecodePath::Hardware));
    // After a fall back (its own WARN): the path follows, nothing is noted.
    assert_eq!(
        on_gpu.observe(DecodePath::Software, false),
        PathNote::Nothing
    );
    assert_eq!(on_gpu.last(), Some(DecodePath::Software));
    // A software reader's pictures are never noted.
    let mut software = PathTracker::default();
    assert_eq!(
        software.observe(DecodePath::Software, false),
        PathNote::Nothing
    );
    assert_eq!(software.last(), Some(DecodePath::Software));
    // MF decoding in software on the D3D path is noted once too.
    let mut silent = PathTracker::default();
    assert_eq!(silent.observe(DecodePath::Software, true), PathNote::First);
    assert_eq!(
        silent.observe(DecodePath::Software, true),
        PathNote::Nothing
    );
}

#[test]
fn a_change_of_path_mid_file_on_the_d3d_path_is_noted() {
    let mut tracker = PathTracker::default();
    assert_eq!(tracker.observe(DecodePath::Hardware, true), PathNote::First);
    // MF's decoder drops to software with no error: noted, once.
    assert_eq!(
        tracker.observe(DecodePath::Software, true),
        PathNote::Changed {
            from: DecodePath::Hardware
        }
    );
    assert_eq!(
        tracker.observe(DecodePath::Software, true),
        PathNote::Nothing
    );
    // And back.
    assert_eq!(
        tracker.observe(DecodePath::Hardware, true),
        PathNote::Changed {
            from: DecodePath::Software
        }
    );
    assert_eq!(tracker.last(), Some(DecodePath::Hardware));
    assert_eq!(tracker.changes(), 2);
}

#[test]
fn every_change_of_path_is_counted_a_fall_backs_too() {
    let mut tracker = PathTracker::default();
    assert_eq!(tracker.changes(), 0);
    tracker.observe(DecodePath::Hardware, true);
    tracker.observe(DecodePath::Hardware, true);
    assert_eq!(tracker.changes(), 0, "one path so far");
    // The mid-stream fall back: the reader is off the D3D path, nothing is
    // noted, but the run now mixes two paths.
    assert_eq!(
        tracker.observe(DecodePath::Software, false),
        PathNote::Nothing
    );
    assert_eq!(tracker.changes(), 1);
    tracker.observe(DecodePath::Software, false);
    assert_eq!(tracker.changes(), 1);
    // A software reader never changes.
    let mut software = PathTracker::default();
    software.observe(DecodePath::Software, false);
    software.observe(DecodePath::Software, false);
    assert_eq!(software.changes(), 0);
}

#[test]
fn a_host_out_of_memory_is_never_a_reason_to_leave_the_gpu() {
    // The pipeline drops that one picture; the GPU decoder is fine.
    let error = DecoderError::FrameAlloc(12_441_600);
    assert_eq!(on_decode_error(true, &error), OnDecodeError::Propagate);
    assert_eq!(on_decode_error(false, &error), OnDecodeError::Propagate);
}

// ---------------------------------------------------------------------------
// Where a software reopen goes on
// ---------------------------------------------------------------------------

/// What the reader does with a decoded picture at `ts`: drop it unread when
/// `skips` says so, else hand it over. Whether it was handed over.
fn take(resume: &mut Resume, ts: u64) -> bool {
    if resume.skips(ts) {
        return false;
    }
    resume.delivered(ts);
    true
}

#[test]
fn a_fresh_reader_hands_every_picture_over_and_reopens_from_the_start() {
    let mut resume = Resume::default();
    assert_eq!(resume.reopen(), None, "nothing handed over, no seek");
    for ts in [0, 33, 66] {
        assert!(take(&mut resume, ts), "{ts}");
    }
}

#[test]
fn a_reopen_seeks_to_the_last_picture_and_drops_the_ones_through_it() {
    let mut resume = Resume::default();
    for ts in [0, 33, 66, 100] {
        assert!(take(&mut resume, ts));
    }
    assert_eq!(resume.reopen(), Some(100));
    // The seek lands on the keyframe before 100: decoded again, dropped.
    for ts in [0, 33, 66, 99, 100] {
        assert!(!take(&mut resume, ts), "{ts} was handed over already");
    }
    assert!(take(&mut resume, 101), "the first new picture");
    assert!(take(&mut resume, 133));
}

#[test]
fn a_reopen_right_after_a_seek_goes_to_the_seek_target_and_drops_nothing() {
    let mut resume = Resume::default();
    assert!(take(&mut resume, 0));
    assert!(take(&mut resume, 33));
    resume.on_seek(5_000);
    assert_eq!(resume.reopen(), Some(5_000));
    // MF lands on the keyframe before 5 000; the caller asked for it.
    assert!(take(&mut resume, 4_800));
}

#[test]
fn a_seek_clears_a_pending_drop() {
    let mut resume = Resume::default();
    assert!(take(&mut resume, 2_000));
    assert_eq!(resume.reopen(), Some(2_000));
    assert!(!take(&mut resume, 1_900));
    // The caller seeks back: what comes now was asked for.
    resume.on_seek(0);
    assert!(take(&mut resume, 0));
    assert!(take(&mut resume, 33));
}

#[test]
fn a_seek_then_pictures_reopen_at_the_last_picture() {
    let mut resume = Resume::default();
    resume.on_seek(5_000);
    assert!(take(&mut resume, 4_800));
    assert!(take(&mut resume, 4_833));
    assert_eq!(resume.reopen(), Some(4_833));
    assert!(!take(&mut resume, 4_833));
    assert!(take(&mut resume, 4_866));
}

// ---------------------------------------------------------------------------
// The counters
// ---------------------------------------------------------------------------

#[test]
fn the_counters_count_each_outcome_on_its_own() {
    let counters = HwCounters::zero();
    assert_eq!(counters.snapshot(), HwDecodeStats::default());
    counters.requested();
    counters.requested();
    counters.requested();
    counters.requested();
    counters.first_picture(DecodePath::Hardware);
    counters.first_picture(DecodePath::Hardware);
    counters.first_picture(DecodePath::Software);
    counters.fell_back(&HwFallback {
        stage: FallbackStage::Open,
        reason: "no GPU adapter".into(),
    });
    counters.fell_back(&HwFallback {
        stage: FallbackStage::MidStream,
        reason: "device removed".into(),
    });
    counters.fell_back(&HwFallback {
        stage: FallbackStage::MidStream,
        reason: "device hung".into(),
    });
    counters.path_changed();
    counters.path_changed();
    counters.path_changed();
    // #282: a counter each, never the other's.
    for _ in 0..5 {
        counters.scaled_open();
    }
    counters.scale_refused();
    counters.scale_refused();
    // #279 P3a: GPU-resident opens, their own counter.
    for _ in 0..6 {
        counters.resident_open();
    }
    assert_eq!(
        counters.snapshot(),
        HwDecodeStats {
            requested: 4,
            gpu_decodes: 2,
            mf_software: 1,
            open_fallbacks: 1,
            mid_stream_fallbacks: 2,
            path_changes: 3,
            last_fallback: Some("mid-stream: device hung".into()),
            scaled_opens: 5,
            scale_refusals: 2,
            resident_opens: 6,
        }
    );
}

#[test]
fn the_process_counters_are_one_instance() {
    assert!(std::ptr::eq(hw_counters(), hw_counters()));
    let before = hw_counters().snapshot().requested;
    hw_counters().requested();
    // Other tests never touch the process counters, but stay monotonic-safe.
    assert!(hw_counters().snapshot().requested > before);
}

// ---------------------------------------------------------------------------
// The handed-over size of a D3D11 picture (#223 follow-up: the green strip)
// ---------------------------------------------------------------------------

/// The bug: NVDEC pads the surface and the current type's frame size to 16
/// rows, and the padding was handed over as picture rows (Y = U = V = 0, a
/// green strip at the bottom). Sizes measured on SNV with the decode bench.
#[test]
fn a_d3d_picture_is_the_streams_own_size_never_the_padded_surface() {
    assert_eq!(visible_size((1920, 1088), Some((1920, 1080))), (1920, 1080));
    assert_eq!(visible_size((2048, 864), Some((2048, 858))), (2048, 858));
    assert_eq!(visible_size((2560, 1360), Some((2560, 1350))), (2560, 1350));
    assert_eq!(
        visible_size((1920, 1088), Some((1918, 1088))),
        (1918, 1088),
        "padded columns, full height"
    );
    assert_eq!(visible_size((2560, 1440), Some((2560, 1440))), (2560, 1440));
}

#[test]
fn a_native_size_that_is_unknown_or_does_not_fit_keeps_the_decoded_size() {
    let decoded = (1920, 1088);
    assert_eq!(visible_size(decoded, None), decoded);
    assert_eq!(visible_size(decoded, Some((0, 1080))), decoded);
    assert_eq!(visible_size(decoded, Some((1920, 0))), decoded);
    assert_eq!(visible_size(decoded, Some((1921, 1080))), decoded);
    assert_eq!(visible_size(decoded, Some((1920, 1089))), decoded);
}
