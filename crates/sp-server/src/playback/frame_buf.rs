//! Shared frame buffer seam (#203).
//!
//! [`SharedFrame`] is a reference-counted pixel buffer shared between the frame
//! PRODUCER and the NDI submit HOLDOVER without copying the pixels. It is the
//! foundation of the allocation-free steady state: every large NV12/BGRA frame
//! used to be a fresh `Vec<u8>` freed right after the SDK released it, so each
//! frame paid a `VirtualAlloc` (demand-zero faults) + `VirtualFree` (a TLB
//! shootdown to every core) — the memory-manager contention that stalls the LED
//! wall under a resident heavy child (#203, box test 8).
//!
//! `Arc<PooledBuf>` — NEVER `Arc<[u8]>`: converting a `Vec<u8>` into an
//! `Arc<[u8]>` COPIES every pixel. The `Arc` refcount is EXACTLY the lifetime the
//! NDI SDK's `send_send_video_async_v2` holdover needs — "the previous buffer
//! stays alive until the next async call returns": the submitter keeps the last
//! [`SharedFrame`] in `prev_frame`, so the bytes the SDK still points at are
//! freed only after the next submit installs a new one, and the idle standby
//! submits the SAME black allocation every boundary (a refcount bump, no copy).
//!
//! #203 round 2b: the inner buffer is a [`PooledBuf`], so when the LAST owner
//! drops (holdover replacement, pacer-repeat replacement, handoff coalesce, seek
//! flush) the allocation is RECYCLED into `sp_decoder::frame_pool` for the next
//! decoded frame instead of freed — removing the per-frame `VirtualAlloc`/
//! `VirtualFree` churn. The recycle happens exactly in `PooledBuf`'s `Drop`,
//! which the `Arc` fires only once every holder is gone, so a buffer the SDK may
//! still point at is never reused early.

use sp_core::blend::Q8_ONE;
use sp_core::fit::Place;
use sp_decoder::frame_pool::PooledBuf;
use std::fmt;
use std::ops::Deref;
use std::sync::Arc;

/// A reference-counted pixel buffer shared without copying (see the module doc).
#[derive(Clone)]
pub struct SharedFrame(Arc<Shared>);

/// The pixel buffer, and (#279 P3a) whether it is a standby black, and
/// (#388 / #392 gap 3) how it is placed on every target, and (#388 review)
/// the gain its bytes were faded over black at (Q8, 256 = none).
struct Shared {
    buf: PooledBuf,
    black: bool,
    place: Place,
    gain_q8: u32,
}

impl SharedFrame {
    /// Wrap owned pixels. One small `Arc` header allocation; the pixel buffer is
    /// MOVED in, never copied.
    pub fn new(data: Vec<u8>) -> Self {
        Self::wrap(PooledBuf::from(data), false, Place::Target)
    }

    /// Copy borrowed pixels into a buffer taken from `sp_decoder::frame_pool`
    /// (#147 round 10): a caller that must keep its own slice still pays the
    /// byte copy, but never a fresh per-frame allocation. Recycled on the last
    /// drop like every other `SharedFrame`.
    pub fn copy_from_slice(src: &[u8]) -> Self {
        Self::wrap(PooledBuf::copy_from_slice(src), false, Place::Target)
    }

    /// #279 P3a: the standby NV12 black ([`BlackNv12`]'s), marked as such:
    /// MAX draws a boundary that shows it as `Composition::Black`, with no
    /// upload (`program_max_ids.rs`).
    pub fn standby_black(data: Vec<u8>) -> Self {
        Self::wrap(PooledBuf::from(data), true, Place::Target)
    }

    /// #392 gap 3: a presentation item's picture (`Part::place`), placed by
    /// its mode on every target (`Nv12Picture::place`, the CPU canvas's
    /// plan): whole (#388: a photo, whose import no longer pads it to 16:9,
    /// stays pillarboxed on the wall, never cropped by MAX's fill of its
    /// width, #267), covering the target cut to it, or stretched over it.
    /// `Place::Target` is [`Self::new`]'s: each target's own rule.
    pub fn placed(data: Vec<u8>, place: Place) -> Self {
        Self::wrap(PooledBuf::from(data), false, place)
    }

    /// #388 review: a picture whose bytes were FADED over black at
    /// `gain_q8` (Q8: a presentation item's fade, #376, or its fade in
    /// from black, #392, `sp_decoder::fade_nv12_into`), placed by `place`
    /// like the picture it was faded from. Its outputs count the rest of
    /// it, 256 − `gain_q8`, as black over the whole canvas (its alpha), so a
    /// faded photo's bars fade with it instead of staying transparent next
    /// to an opaque black box.
    pub fn faded(data: Vec<u8>, place: Place, gain_q8: u32) -> Self {
        Self(Arc::new(Shared {
            buf: PooledBuf::from(data),
            black: false,
            place,
            gain_q8: gain_q8.min(Q8_ONE),
        }))
    }

    fn wrap(buf: PooledBuf, black: bool, place: Place) -> Self {
        Self(Arc::new(Shared {
            buf,
            black,
            place,
            gain_q8: Q8_ONE,
        }))
    }

    /// #388 review: the gain its bytes were faded over black at, Q8 (256 =
    /// not faded: every picture but [`Self::faded`]'s).
    pub fn gain_q8(&self) -> u32 {
        self.0.gain_q8
    }

    /// #388 / #392 gap 3: how it is placed on every target
    /// ([`Self::placed`]; `Place::Target` for any other picture).
    pub fn place(&self) -> Place {
        self.0.place
    }

    /// #279 P3a: whether it is the standby black ([`Self::standby_black`]).
    pub fn is_standby_black(&self) -> bool {
        self.0.black
    }

    /// The pixel buffer length in bytes.
    pub fn len(&self) -> usize {
        self.0.buf.len()
    }

    /// Whether the buffer holds no bytes.
    pub fn is_empty(&self) -> bool {
        self.0.buf.is_empty()
    }

    /// Whether two handles point at the SAME underlying allocation (an `Arc`
    /// pointer identity, NOT a byte comparison). Tests use it to prove the idle
    /// standby submits the same black allocation every slot and the holdover
    /// keeps the previous frame's exact allocation.
    pub fn ptr_eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Deref for SharedFrame {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.0.buf
    }
}

impl fmt::Debug for SharedFrame {
    /// Print only the length — never the pixels (multi-MB) — so a `PacedFrame`
    /// (which derives `Debug` and holds a `SharedFrame`) stays cheap to format.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SharedFrame")
            .field("len", &self.0.buf.len())
            .finish()
    }
}

/// Neutral-black NV12 pixel bytes: Y = studio black 16, interleaved UV = 128.
fn black_nv12_bytes(width: u32, height: u32) -> Vec<u8> {
    let y = (width as usize) * (height as usize);
    let mut data = vec![16u8; y];
    data.resize(y + y / 2, 128u8);
    data
}

/// A constant picture cached for one size: built once by its maker and
/// handed out by `Arc` clone (a refcount bump, no pixel copy); another size
/// builds it again. #279 P1b: the NV12 standby black's cache, shared with
/// NDI's UYVY black (`ndi_feed::BlackUyvy`).
#[derive(Debug, Default)]
pub struct PerSize(Option<(u32, u32, SharedFrame)>);

impl PerSize {
    /// The picture of `width`×`height`, its bytes `make`'s.
    pub fn get(&mut self, width: u32, height: u32, make: fn(u32, u32) -> Vec<u8>) -> SharedFrame {
        self.get_with(width, height, make, SharedFrame::new)
    }

    /// [`get`](Self::get), the bytes wrapped by `wrap` (#279 P3a: the
    /// standby black's mark).
    pub fn get_with(
        &mut self,
        width: u32,
        height: u32,
        make: fn(u32, u32) -> Vec<u8>,
        wrap: fn(Vec<u8>) -> SharedFrame,
    ) -> SharedFrame {
        if let Some((w, h, frame)) = &self.0
            && *w == width
            && *h == height
        {
            return frame.clone();
        }
        let frame = wrap(make(width, height));
        self.0 = Some((width, height, frame.clone()));
        frame
    }
}

/// The standby NV12 black (#147 standby same-path), cached: built once for a
/// size and handed out by `Arc` clone (a refcount bump, no pixel copy); a
/// different size rebuilds it once. The `SP-program` sender's submitter and
/// every playlist pipeline's paced output (`paced_output::PipelineOutput`,
/// #221 lane 3) keep one each.
#[derive(Debug, Default)]
pub struct BlackNv12(PerSize);

impl BlackNv12 {
    /// The neutral NV12 black of `width`×`height`, marked as the standby
    /// black (#279 P3a, [`SharedFrame::is_standby_black`]).
    pub fn get(&mut self, width: u32, height: u32) -> SharedFrame {
        self.0
            .get_with(width, height, black_nv12_bytes, SharedFrame::standby_black)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sp_core::fit::Place;

    #[test]
    fn ptr_eq_is_allocation_identity_not_byte_equality() {
        let a = SharedFrame::new(vec![1u8, 2, 3, 4]);
        let b = a.clone(); // Arc clone — the SAME allocation.
        let c = SharedFrame::new(vec![1u8, 2, 3, 4]); // identical bytes, DIFFERENT allocation.
        assert!(a.ptr_eq(&b), "an Arc clone shares the allocation");
        assert!(
            !a.ptr_eq(&c),
            "identical bytes in a separate allocation are NOT ptr_eq"
        );
    }

    #[test]
    fn new_moves_pixels_len_and_deref_expose_them() {
        let f = SharedFrame::new(vec![9u8; 6]);
        assert_eq!(f.len(), 6);
        assert!(!f.is_empty());
        assert_eq!(&f[..], &[9u8; 6][..]); // Deref -> [u8]
        assert_eq!(f[0], 9);

        let e = SharedFrame::new(Vec::new());
        assert_eq!(e.len(), 0);
        assert!(e.is_empty());
    }

    /// #388 / #392 gap 3: only an item's picture carries its mode; a clone
    /// keeps it, any other picture is placed by the target's own rule.
    #[test]
    fn only_an_item_s_picture_carries_its_mode() {
        for place in [Place::Fit, Place::Fill, Place::Stretch] {
            let item = SharedFrame::placed(vec![1u8; 6], place);
            assert_eq!(item.place(), place);
            assert_eq!(item.clone().place(), place, "a clone too");
            assert!(!item.is_standby_black());
            assert_eq!(&item[..], &[1u8; 6][..]);
            assert_eq!(SharedFrame::copy_from_slice(&item).place(), Place::Target);
        }
        assert_eq!(SharedFrame::new(vec![1u8; 6]).place(), Place::Target);
        let black = SharedFrame::standby_black(vec![16u8; 6]);
        assert_eq!(black.place(), Place::Target);
    }

    /// #388 review: only a faded picture carries a gain under 256 (capped
    /// there), keeping the mode it was given (#392 gap 3); a clone shares it.
    #[test]
    fn only_a_faded_picture_carries_its_gain() {
        let faded = SharedFrame::faded(vec![1u8; 6], Place::Fill, 64);
        assert_eq!((faded.gain_q8(), faded.place()), (64, Place::Fill));
        assert_eq!(faded.clone().gain_q8(), 64, "a clone too");
        assert!(!faded.is_standby_black());
        assert_eq!(&faded[..], &[1u8; 6][..]);
        let song = SharedFrame::faded(vec![1u8; 6], Place::Target, 0);
        assert_eq!(song.place(), Place::Target);
        assert_eq!(
            SharedFrame::faded(vec![1u8; 6], Place::Target, 300).gain_q8(),
            256
        );
        for plain in [
            SharedFrame::new(vec![1u8; 6]),
            SharedFrame::copy_from_slice(&faded),
            SharedFrame::placed(vec![1u8; 6], Place::Fit),
            SharedFrame::standby_black(vec![16u8; 6]),
        ] {
            assert_eq!(plain.gain_q8(), 256);
        }
    }

    #[test]
    fn only_the_standby_black_is_marked() {
        let mut cache = BlackNv12::default();
        let black = cache.get(4, 2);
        assert!(black.is_standby_black());
        assert!(black.clone().is_standby_black(), "a clone too");
        assert!(cache.get(4, 2).ptr_eq(&black), "cached");
        assert_eq!(&black[..], &black_nv12_bytes(4, 2)[..]);
        assert!(!SharedFrame::new(black_nv12_bytes(4, 2)).is_standby_black());
        assert!(!SharedFrame::copy_from_slice(&black).is_standby_black());
        let mut plain = PerSize::default();
        assert!(!plain.get(4, 2, black_nv12_bytes).is_standby_black());
        assert!(cache.get(8, 2).is_standby_black(), "another size too");
    }

    #[test]
    fn debug_prints_the_length_not_the_pixels() {
        let f = SharedFrame::new(vec![0u8; 42]);
        let s = format!("{f:?}");
        assert!(s.contains("SharedFrame"), "{s}");
        assert!(s.contains("42"), "the length is shown: {s}");
    }

    #[test]
    fn last_owner_drop_returns_the_allocation_to_the_pool() {
        // #203 2b: `SharedFrame` holds its `PooledBuf` behind an `Arc` (#279
        // P3a: with the standby-black mark), so when the LAST owner drops,
        // the pixel buffer is RECYCLED into the pool (for the next decoded
        // frame) instead of freed. A unique, large capacity isolates
        // this from every other test's pool traffic — no clear_pool needed.
        use sp_decoder::frame_pool::{pool_len, take};
        const CAP: usize = 1_500_007;
        let f = SharedFrame::new(vec![0u8; CAP]);
        let cap = f.len(); // == CAP == the PooledBuf's capacity (keys the class)
        let clone = f.clone();
        assert_eq!(pool_len(cap), 0, "two owners alive — nothing recycled yet");
        drop(clone);
        assert_eq!(
            pool_len(cap),
            0,
            "one owner still alive — still not recycled"
        );
        let ptr = f.as_ptr();
        drop(f);
        assert_eq!(
            pool_len(cap),
            1,
            "the last-owner drop recycled the allocation"
        );
        let again = take(cap);
        assert_eq!(again.as_ptr(), ptr, "recycled the SAME allocation");
    }
}
