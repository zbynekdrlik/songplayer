//! #223 S3b + #279: a reader that leaves the GPU path, on the H.264 fixture.
//!
//! `windows-latest` has no GPU, and its WARP refuses the video device a
//! producer asks for (`sp_gpu`'s `tests/video_device.rs`), so no reader
//! decodes on the D3D path here. What CI runs is the way off it: a
//! `GpuResident` open on a producer whose ring is dead
//! (`ProducerGpu::kill_ring_for_test` on a WARP producer: what a lost device
//! leaves) falls back at open with exactly that reason
//! (`assert_fell_back_at_open`), and every picture must be the SAME NV12 the
//! software reader decodes, compared pixel by pixel over the fixture's
//! visible 160×120. A failed open or decode FAILS here; nothing is skipped.
//!
//! DXVA decode is measured by the box's decode bench (`decode-bench` with
//! `"resident": true`: `decode_path: "hardware"`, `path_changes: 0`), the
//! copy into the ring by `mf_gpu_resident.rs`. A seek and a decode error
//! (the mid-stream fall back) ON the D3D path are proven nowhere: the bench
//! neither seeks nor forces a fall back. Their code is shared with what CI
//! does run: the decisions in `hw_decode_tests.rs` (Linux), the seek parity
//! and the software reopen through one injected decode failure
//! (`fail_next_read_for_test`: the reader must go on where it stopped, no
//! picture lost or handed over twice).
//!
//! Every test that changes or reads the process-wide `hw_counters()` (a
//! `GpuResident` open, an injected mid-stream fall back) holds `COUNTERS`,
//! so a counter's change is that test's own and is pinned exactly.

#![cfg(windows)]

use std::sync::{Arc, Mutex, MutexGuard};

use sp_decoder::{
    DecodeMode, DecodePath, DecodedVideoFrame, FallbackStage, MediaFoundationVideoReader,
    MediaStream, VideoStream, hw_counters,
};
use sp_gpu::ProducerGpu;

/// The fixture's own picture: 160×120 (MF may pad the height to 128).
const W: usize = 160;
const H: usize = 120;

/// One counter-touching test at a time (the module doc).
static COUNTERS: Mutex<()> = Mutex::new(());

fn counters_alone() -> MutexGuard<'static, ()> {
    COUNTERS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn fixture() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("black_3s.mp4")
}

/// The visible 160×120 of a picture, Y rows then UV rows, read through the
/// picture's own stride and height (the layout every consumer reads).
fn visible(frame: &DecodedVideoFrame) -> Vec<u8> {
    let stride = frame.stride as usize;
    let rows = frame.height as usize;
    assert!(
        stride >= W && rows >= H,
        "{}x{} stride {stride}",
        frame.width,
        rows
    );
    assert!(
        frame.data.len() >= stride * (rows + rows.div_ceil(2)),
        "a whole NV12 picture: {} bytes, stride {stride}, {rows} rows",
        frame.data.len()
    );
    let mut out = Vec::with_capacity(W * H * 3 / 2);
    for y in 0..H {
        out.extend_from_slice(&frame.data[y * stride..y * stride + W]);
    }
    let uv = stride * rows;
    for y in 0..H.div_ceil(2) {
        let row = uv + y * stride;
        out.extend_from_slice(&frame.data[row..row + W]);
    }
    out
}

/// Every picture of `reader`: its timestamp and its visible bytes. After
/// each one the reader names a real path.
fn decode_all(reader: &mut MediaFoundationVideoReader, what: &str) -> Vec<(u64, Vec<u8>)> {
    let mut pictures = Vec::new();
    while let Some(frame) = reader
        .next_frame()
        .unwrap_or_else(|e| panic!("{what}: decode {}: {e}", pictures.len()))
    {
        assert!(
            matches!(
                reader.decode_path(),
                Some(DecodePath::Hardware | DecodePath::Software)
            ),
            "{what}: picture {} has no path",
            pictures.len()
        );
        pictures.push((frame.timestamp_ms, visible(&frame)));
    }
    assert!(pictures.len() > 30, "{what}: {} pictures", pictures.len());
    pictures
}

fn software_pictures() -> Vec<(u64, Vec<u8>)> {
    let mut reader = MediaFoundationVideoReader::open(&fixture()).expect("software open");
    assert!(matches!(reader.decode_mode(), DecodeMode::Software));
    let pictures = decode_all(&mut reader, "software");
    assert_eq!(reader.decode_path(), Some(DecodePath::Software));
    assert_eq!(reader.hw_adapter(), None);
    assert!(reader.hw_fallback().is_none());
    pictures
}

/// The same pictures, at the same timestamps, byte for byte.
fn assert_same_pictures(got: &[(u64, Vec<u8>)], want: &[(u64, Vec<u8>)], what: &str) {
    assert_eq!(got.len(), want.len(), "{what}: picture count");
    for (i, ((got_ts, got_px), (want_ts, want_px))) in got.iter().zip(want).enumerate() {
        assert_eq!(got_ts, want_ts, "{what}: picture {i}'s timestamp");
        if got_px != want_px {
            let at = got_px.iter().zip(want_px).position(|(a, b)| a != b);
            panic!("{what}: picture {i} (ts {got_ts}) differs from software at byte {at:?}");
        }
    }
}

/// A `GpuResident` open of the fixture on a producer whose ring is dead.
fn open_on_a_dead_producer() -> MediaFoundationVideoReader {
    let producer =
        ProducerGpu::new_warp().unwrap_or_else(|e| panic!("WARP must make the producer: {e}"));
    producer.kill_ring_for_test();
    let producer = Arc::new(producer);
    let mode = DecodeMode::GpuResident(Arc::clone(&producer));
    let reader = MediaFoundationVideoReader::open_with(&fixture(), mode, None)
        .expect("a GPU open never fails on a file software opens");
    assert!(
        matches!(reader.decode_mode(), DecodeMode::GpuResident(asked) if Arc::ptr_eq(&asked, &producer)),
        "what was asked for"
    );
    reader
}

/// The reader never ran on the D3D path and fell back at open, naming the
/// dead ring.
fn assert_fell_back_at_open(reader: &MediaFoundationVideoReader) {
    assert_eq!(reader.hw_adapter(), None, "never on the D3D path");
    let fallback = reader.hw_fallback().expect("the open falls back");
    assert_eq!(fallback.stage, FallbackStage::Open, "{fallback:?}");
    assert_eq!(
        fallback.reason,
        "the producer's ring is dead (its device was lost)"
    );
}

/// A refused GPU open falls back at open (counted once, and reported as the
/// last fall back), and every picture is decoded in software, on one path,
/// and is the software reader's.
#[test]
fn a_refused_gpu_open_falls_back_and_decodes_what_software_decodes() {
    let _alone = counters_alone();
    let before = hw_counters().snapshot();
    let mut reader = open_on_a_dead_producer();
    assert_fell_back_at_open(&reader);
    let after = hw_counters().snapshot();
    assert_eq!(
        after.requested,
        before.requested + 1,
        "the request is counted"
    );
    assert_eq!(
        after.resident_opens, before.resident_opens,
        "no GPU-resident open"
    );
    assert_eq!(
        after.open_fallbacks,
        before.open_fallbacks + 1,
        "the open fall back is counted"
    );
    assert_eq!(
        after.last_fallback,
        reader.hw_fallback().map(|f| f.describe()),
        "the last fall back is this one"
    );
    let pictures = decode_all(&mut reader, "refused GPU open");
    assert_eq!(reader.decode_path(), Some(DecodePath::Software));
    assert_eq!(reader.path_changes(), 0, "one path for the whole file");
    assert_same_pictures(&pictures, &software_pictures(), "refused GPU open");
}

/// The fixture's one keyframe is at 0, so a seek to the middle lands there.
/// Each reader first decodes 60 pictures (past 1 900 ms) and then seeks BACK
/// to the middle: a seek that did nothing would hand over the 61st picture
/// (~2 000 ms), a real one a picture at or before the target. The
/// `GpuResident` reader fell back at open (asserted), so this pins its seek
/// on the software path (`Resume::on_seek` + `SetCurrentPosition`).
#[test]
fn a_reader_that_fell_back_seeks_to_the_picture_software_seeks_to() {
    let first_after_seek = |mut reader: MediaFoundationVideoReader, what: &str| {
        for i in 0..60 {
            reader
                .next_frame()
                .unwrap_or_else(|e| panic!("{what}: decode {i}: {e}"))
                .unwrap_or_else(|| panic!("{what}: picture {i}"));
        }
        let target = reader.duration_ms() / 2;
        reader
            .seek(target)
            .unwrap_or_else(|e| panic!("{what}: seek: {e}"));
        let frame = reader
            .next_frame()
            .unwrap_or_else(|e| panic!("{what}: decode after the seek: {e}"))
            .unwrap_or_else(|| panic!("{what}: a picture after the seek"));
        assert!(
            frame.timestamp_ms <= target,
            "{what}: the seek moved back to {target} ms or before, got {} ms",
            frame.timestamp_ms
        );
        (frame.timestamp_ms, visible(&frame))
    };
    let _alone = counters_alone();
    let fell_back = open_on_a_dead_producer();
    assert_fell_back_at_open(&fell_back);
    let software = MediaFoundationVideoReader::open(&fixture()).expect("software open");
    assert_same_pictures(
        &[first_after_seek(fell_back, "fell back")],
        &[first_after_seek(software, "software")],
        "the first picture after a seek",
    );
}

/// A reader decodes 10 pictures, one decode error is injected, and the rest
/// must be exactly the uninterrupted software sequence. The caller holds
/// `COUNTERS`.
fn assert_goes_on_after_a_mid_stream_fallback(mut reader: MediaFoundationVideoReader, what: &str) {
    let want = software_pictures();
    let before = hw_counters().snapshot().mid_stream_fallbacks;
    let mut got = Vec::new();
    for _ in 0..10 {
        let frame = reader.next_frame().expect("decode").expect("a picture");
        got.push((frame.timestamp_ms, visible(&frame)));
    }
    reader.fail_next_read_for_test();
    // The fixture's one keyframe is at 0: the reopen decodes pictures 0..=9
    // again and must drop them.
    got.extend(decode_all(&mut reader, what));
    let fallback = reader.hw_fallback().expect("the reader fell back");
    assert_eq!(fallback.stage, FallbackStage::MidStream, "{what}");
    assert!(fallback.reason.contains("injected"), "{what}: {fallback:?}");
    assert_eq!(reader.decode_path(), Some(DecodePath::Software), "{what}");
    let after = hw_counters().snapshot();
    assert_eq!(after.mid_stream_fallbacks, before + 1, "{what}: counted");
    assert_eq!(
        after.last_fallback,
        Some(fallback.describe()),
        "{what}: the last fall back is this one"
    );
    assert_same_pictures(&got, &want, what);
}

#[test]
fn a_software_reader_goes_on_where_it_stopped_after_a_mid_stream_fallback() {
    let _alone = counters_alone();
    let reader = MediaFoundationVideoReader::open(&fixture()).expect("software open");
    assert_goes_on_after_a_mid_stream_fallback(reader, "software reader");
}

/// A decode error on the D3D path cannot be reached on CI. What this adds to
/// the software reader above: a `GpuResident` reader that fell back at open,
/// given one injected decode error (the hook arms the once-per-file gate,
/// which such a reader never arms itself), goes on exactly as software
/// does, and its fall back is then the mid-stream one.
#[test]
fn a_reader_that_fell_back_at_open_goes_on_after_an_injected_decode_error() {
    let _alone = counters_alone();
    let reader = open_on_a_dead_producer();
    assert_fell_back_at_open(&reader);
    assert_goes_on_after_a_mid_stream_fallback(reader, "fell-back reader");
}
