//! Tests for a boundary's picture (#279 P2): either kind, compared by
//! identity, and the preview's misses counted and WARNed.

use std::time::Duration;

use sp_gpu::{FakeRing, GpuFrame};

use super::{PREVIEW_MISS_WARN_EVERY_100NS, Picture, PreviewMisses};
use crate::playback::frame_buf::SharedFrame;

/// A ring frame of a `width`×`height` picture in `ring`.
fn frame(ring: &FakeRing, width: u32, height: u32) -> GpuFrame {
    ring.frame(width, height, Duration::ZERO)
        .unwrap_or_else(|e| panic!("a free slot: {e}"))
}

#[test]
fn a_cpu_picture_is_its_bytes() {
    let bytes = SharedFrame::new(vec![7u8; 6]);
    let picture = Picture::from(bytes.clone());
    assert_eq!(picture.len(), 6);
    assert!(!picture.is_empty());
    assert!(picture.cpu().is_some_and(|f| f.ptr_eq(&bytes)));
    assert!(picture.gpu().is_none());
    let empty = Picture::Cpu(SharedFrame::new(Vec::new()));
    assert!(empty.is_empty());
}

#[test]
fn a_gpu_picture_holds_no_bytes() {
    let ring = FakeRing::new(1);
    let frame = frame(&ring, 1920, 1080);
    let picture = Picture::from(frame.clone());
    assert_eq!(picture.len(), 0);
    assert!(picture.is_empty());
    assert!(picture.cpu().is_none());
    assert!(picture.gpu().is_some_and(|f| f.ptr_eq(&frame)));
}

#[test]
fn the_same_picture_is_a_clone_of_the_same_allocation_or_frame() {
    let ring = FakeRing::new(2);
    let a = Picture::Cpu(SharedFrame::new(vec![1u8; 4]));
    let same_bytes = Picture::Cpu(SharedFrame::new(vec![1u8; 4]));
    let g = Picture::Gpu(frame(&ring, 64, 64));
    let other_g = Picture::Gpu(frame(&ring, 64, 64));
    assert!(a.ptr_eq(&a.clone()));
    assert!(!a.ptr_eq(&same_bytes), "equal bytes, another allocation");
    assert!(g.ptr_eq(&g.clone()));
    assert!(!g.ptr_eq(&other_g), "another slot");
    assert!(!a.ptr_eq(&g));
    assert!(!g.ptr_eq(&a));
}

#[test]
fn the_preview_s_misses_are_warned_at_most_once_a_minute() {
    let ring = FakeRing::new(1);
    let frame = frame(&ring, 64, 64);
    let minute = PREVIEW_MISS_WARN_EVERY_100NS;
    assert_eq!(minute, 600_000_000, "60 s");
    let mut misses = PreviewMisses::default();
    assert!(misses.note(&frame, 0), "the first: warned");
    assert!(!misses.note(&frame, 1));
    assert!(!misses.note(&frame, minute - 1));
    assert!(misses.note(&frame, minute), "a minute after the last WARN");
    assert!(!misses.note(&frame, minute + 1));
    assert_eq!(misses.count(), 5);
}

#[test]
fn a_picture_prints_its_kind_and_size_never_its_pixels() {
    let ring = FakeRing::new(1);
    let cpu = format!("{:?}", Picture::Cpu(SharedFrame::new(vec![0u8; 42])));
    assert!(cpu.starts_with("Cpu(") && cpu.contains("42"), "{cpu}");
    let gpu = format!("{:?}", Picture::Gpu(frame(&ring, 640, 360)));
    assert!(
        gpu.starts_with("Gpu(") && gpu.contains("640") && gpu.contains("360"),
        "{gpu}"
    );
}

/// A pipeline's ring holds the decode queue's pictures, 8 more for the
/// pacer, the handoff, MAX's queue and the compositor (plan §5.4), and the
/// program's whole queue: a standing `SP-program` sender fills it (#425),
/// and the decoder must still find a slot.
#[test]
fn a_pipeline_ring_also_holds_the_programs_whole_queue() {
    assert_eq!(
        sp_gpu::RING_CAPACITY,
        12 + 8 + crate::playback::program_bus::PROGRAM_QUEUE_BOUND
    );
}

#[cfg(windows)]
#[test]
fn the_rings_twelve_are_the_decode_queue() {
    assert_eq!(crate::playback::pipeline_paced::DECODE_QUEUE_BOUND, 12);
}
