//! #378: the slideshow's crossfade through the real pacer, on a settable
//! clock: the ended item's picture bridges the idle stretch and the next
//! item's pre-roll, then each new picture goes out blended under it with a
//! falling weight, and plainly once the fade is over.

use std::collections::VecDeque;

use sp_ndi::AudioFrame;

use super::{BRIDGE_BOUNDARIES, cross_weight_q8};
use crate::playback::frame_buf::SharedFrame;
use crate::playback::pacer::{FrameBlend, PacedFrame, PacedSink, Pacer, StandbyBlack};
use crate::playback::picture::Picture;
use crate::playback::wallclock::{SettableClock, WallClock};

/// The k-th grid boundary at 30 fps, 100 ns.
fn b(k: i64) -> i64 {
    k * 10_000_000 / 30
}

/// One second, 100 ns.
const SECOND: i64 = 10_000_000;

#[test]
fn the_old_picture_s_weight_falls_from_255_to_the_end_of_the_fade() {
    assert_eq!(
        cross_weight_q8(-3_000, SECOND),
        Some(255),
        "before its start"
    );
    assert_eq!(cross_weight_q8(0, SECOND), Some(255));
    assert_eq!(cross_weight_q8(SECOND / 4, SECOND), Some(192));
    assert_eq!(cross_weight_q8(SECOND / 2, SECOND), Some(128));
    assert_eq!(cross_weight_q8(SECOND - 1, SECOND), Some(1));
    assert_eq!(cross_weight_q8(SECOND, SECOND), None, "over");
    assert_eq!(cross_weight_q8(0, 0), None, "no fade");
    assert_eq!(cross_weight_q8(0, -1), None);
    assert_eq!(BRIDGE_BOUNDARIES, 30);
}

/// What a boundary carried: its picture, and the picture blended over it
/// with the weight.
#[derive(Default)]
struct Rec {
    out: Vec<(Picture, Option<(Picture, u32)>)>,
}

impl PacedSink for Rec {
    fn emit(&mut self, video: &PacedFrame, _audio: &[AudioFrame], _v: i64, _a: i64) {
        self.out.push((video.video.clone(), None));
    }
    fn emit_blended(
        &mut self,
        video: &PacedFrame,
        blend: FrameBlend,
        _audio: &[AudioFrame],
        _v: i64,
        _a: i64,
    ) {
        self.out
            .push((video.video.clone(), Some((blend.video, blend.weight_q8))));
    }
}

fn picture(byte: u8, w: usize) -> Picture {
    Picture::Cpu(SharedFrame::new(vec![byte; w * 2 * 3 / 2]))
}

fn frame(video: &Picture, w: u32, pts_100ns: i64) -> PacedFrame {
    PacedFrame {
        pts_ns: pts_100ns * 100,
        width: w,
        height: 2,
        stride: w,
        video: video.clone(),
        audio: vec![],
    }
}

fn black(video: &Picture) -> StandbyBlack<'_> {
    StandbyBlack {
        width: 4,
        height: 2,
        stride: 4,
        video,
    }
}

struct Rig {
    pacer: Pacer,
    clk: SettableClock,
    black: Picture,
    rec: Rec,
    /// The boundary the last item played from.
    start: i64,
}

impl Rig {
    fn new() -> Self {
        let (wall, clk) = WallClock::settable(0);
        let pacer = Pacer::with_wallclock(30, true, wall);
        Self {
            pacer,
            clk,
            black: picture(16, 4),
            rec: Rec::default(),
            start: 0,
        }
    }

    /// An item's pre-roll (ready on the 3rd poll), then `n` boundaries of
    /// its picture `video` (width `w`), one frame a boundary from pts 0.
    fn play(&mut self, video: &Picture, w: u32, n: i64) {
        let mut polls = 0;
        let clk = self.clk.clone();
        self.pacer.preroll(
            black(&self.black),
            &mut self.rec,
            || {
                polls += 1;
                (polls >= 3).then_some(())
            },
            |_, until| clk.set(until),
        );
        let start = self.pacer.next_boundary_100ns();
        self.start = start;
        let mut frames: VecDeque<PacedFrame> = (0..n).map(|k| frame(video, w, b(k))).collect();
        for k in 0..n {
            self.clk.set(start + b(k));
            self.pacer.service(|| frames.pop_front(), &mut self.rec);
        }
    }

    /// `n` more boundaries of the item playing, its pictures one a
    /// boundary on from where it is.
    fn play_on(&mut self, video: &Picture, w: u32, n: i64) {
        for _ in 0..n {
            let at = self.pacer.next_boundary_100ns();
            self.clk.set(at);
            let mut next = Some(frame(video, w, at - self.start));
            self.pacer.service(|| next.take(), &mut self.rec);
        }
    }

    /// `n` idle boundaries.
    fn idle(&mut self, n: i64) {
        for _ in 0..n {
            let at = self.pacer.next_boundary_100ns();
            self.clk.set(at);
            self.pacer.service_idle(black(&self.black), &mut self.rec);
        }
    }

    /// The boundaries recorded since `from`.
    fn since(&self, from: usize) -> &[(Picture, Option<(Picture, u32)>)] {
        &self.rec.out[from..]
    }
}

#[test]
fn a_slideshow_item_crossfades_in_from_the_picture_before_it() {
    let mut rig = Rig::new();
    let (a, c) = (picture(50, 8), picture(200, 8));
    rig.play(&a, 8, 10);
    rig.pacer.bridge_to_next();
    let mark = rig.rec.out.len();
    rig.idle(3);
    assert!(
        rig.since(mark)
            .iter()
            .all(|(p, x)| p.ptr_eq(&a) && x.is_none()),
        "the idle stretch keeps the ended item's picture"
    );
    rig.pacer.arm_crossfade(1_000);
    let mark = rig.rec.out.len();
    rig.play(&c, 8, 40);
    let out = rig.since(mark);
    let preroll = out.iter().take_while(|(p, _)| p.ptr_eq(&a)).count();
    assert!(
        preroll >= 2,
        "the pre-roll holds the picture before: {preroll}"
    );
    let item = &out[preroll..];
    assert_eq!(item.len(), 40);
    // 30 pictures inside the 1 s fade: the new one under the old, the old's
    // weight falling from 255; then the new one alone.
    let mut last = 256;
    for (k, (p, x)) in item.iter().enumerate() {
        assert!(p.ptr_eq(&c), "{k}: the new item's picture");
        match (k < 30, x) {
            (true, Some((old, w))) => {
                assert!(old.ptr_eq(&a), "{k}");
                assert_eq!(Some(*w), cross_weight_q8(b(k as i64), SECOND), "{k}");
                assert!(*w < last, "{k}: falls");
                last = *w;
            }
            (false, None) => {}
            other => panic!("{k}: {:?}", other.1.as_ref().map(|x| x.1)),
        }
    }
}

#[test]
fn the_bridge_ends_after_a_second_with_no_next_item() {
    let mut rig = Rig::new();
    let a = picture(50, 8);
    rig.play(&a, 8, 5);
    rig.pacer.bridge_to_next();
    let mark = rig.rec.out.len();
    rig.idle(40);
    let out = rig.since(mark);
    assert!(out[..30].iter().all(|(p, _)| p.ptr_eq(&a)));
    assert!(
        out[30..].iter().all(|(p, _)| p.ptr_eq(&rig.black)),
        "then black"
    );
}

#[test]
fn no_slideshow_no_other_size_and_a_seek_all_cut() {
    // No crossfade asked (a song, the slideshow off): the black pre-roll,
    // no blend, and the bridge forgotten.
    let mut rig = Rig::new();
    let (a, c) = (picture(50, 8), picture(200, 8));
    rig.play(&a, 8, 5);
    rig.pacer.bridge_to_next();
    rig.pacer.arm_crossfade(0);
    let mark = rig.rec.out.len();
    rig.play(&c, 8, 5);
    let out = rig.since(mark);
    assert!(out.iter().all(|(p, x)| !p.ptr_eq(&a) && x.is_none()));
    // Another size: held through the pre-roll, never blended.
    let wide = picture(90, 12);
    rig.pacer.bridge_to_next();
    rig.pacer.arm_crossfade(1_000);
    let mark = rig.rec.out.len();
    rig.play(&wide, 12, 5);
    let out = rig.since(mark);
    assert!(out.iter().all(|(_, x)| x.is_none()), "a cut");
    assert!(
        rig.pacer.standby_fill.as_ref().unwrap().cross.is_none(),
        "let go"
    );
    assert!(out.last().unwrap().0.ptr_eq(&wide));
    // A seek forgets the crossfade: the item's pictures after it go plainly.
    rig.pacer.bridge_to_next();
    rig.pacer.arm_crossfade(1_000);
    let narrow = picture(120, 12);
    rig.pacer.anchor_seek();
    let mark = rig.rec.out.len();
    let start = rig.pacer.next_boundary_100ns();
    let mut frames: VecDeque<PacedFrame> = (0..5).map(|k| frame(&narrow, 12, b(k))).collect();
    for k in 0..5 {
        rig.clk.set(start + b(k));
        rig.pacer.service(|| frames.pop_front(), &mut rig.rec);
    }
    assert!(rig.since(mark).iter().all(|(_, x)| x.is_none()));
}

#[test]
fn a_photo_held_at_one_picture_a_second_crossfades_by_the_boundary() {
    // A photo imported before #378: a 2 h file of one picture a second.
    // The fade falls on every boundary all the same, never 255 for a
    // second and then a cut.
    let mut rig = Rig::new();
    let (a, c) = (picture(50, 8), picture(200, 8));
    rig.play(&a, 8, 10);
    rig.pacer.bridge_to_next();
    rig.idle(2);
    rig.pacer.arm_crossfade(1_000);
    let mark = rig.rec.out.len();
    let mut polls = 0;
    let clk = rig.clk.clone();
    rig.pacer.preroll(
        black(&rig.black),
        &mut rig.rec,
        || {
            polls += 1;
            (polls >= 3).then_some(())
        },
        |_, until| clk.set(until),
    );
    let start = rig.pacer.next_boundary_100ns();
    let mut frames: VecDeque<PacedFrame> = [0, SECOND, 2 * SECOND]
        .iter()
        .map(|pts| frame(&c, 8, *pts))
        .collect();
    for k in 0..40 {
        rig.clk.set(start + b(k));
        rig.pacer.service(|| frames.pop_front(), &mut rig.rec);
    }
    let out = rig.since(mark);
    let preroll = out.iter().take_while(|(p, _)| p.ptr_eq(&a)).count();
    let item = &out[preroll..];
    // The pre-roll's last service may be the item's first wait.
    assert!(item.len() >= 39, "{}", item.len());
    for (k, (p, x)) in item.iter().enumerate() {
        assert!(p.ptr_eq(&c), "{k}");
        let want = cross_weight_q8(b(k as i64), SECOND);
        assert_eq!(x.as_ref().map(|(_, w)| *w), want, "{k}");
        if let Some((old, _)) = x {
            assert!(old.ptr_eq(&a), "{k}");
        }
    }
    assert!(
        item[..30].iter().all(|(_, x)| x.is_some()),
        "the whole second"
    );
    let blended = item.iter().filter(|(_, x)| x.is_some()).count() as u64;
    assert_eq!(rig.pacer.stats().crossfade_boundaries, blended, "counted");
    // A next item's crossfade counts on from there.
    rig.pacer.bridge_to_next();
    rig.pacer.arm_crossfade(1_000);
    rig.play(&a, 8, 40);
    assert_eq!(rig.pacer.stats().crossfade_boundaries, blended + 30);
}

#[test]
fn an_old_picture_never_comes_back_after_black() {
    // The bridge ran out (the last item, no loop; a slow next Play), or
    // there was none (a stop): the next item opens from black, plainly.
    for expired in [true, false] {
        let mut rig = Rig::new();
        let (a, c) = (picture(50, 8), picture(200, 8));
        rig.play(&a, 8, 5);
        if expired {
            rig.pacer.bridge_to_next();
            rig.idle(BRIDGE_BOUNDARIES as i64 + 5);
        }
        rig.pacer.arm_crossfade(1_000);
        let mark = rig.rec.out.len();
        rig.play(&c, 8, 10);
        let out = rig.since(mark);
        assert!(
            out.iter().all(|(p, x)| !p.ptr_eq(&a) && x.is_none()),
            "expired {expired}: no old picture, no blend"
        );
    }
}

#[test]
fn the_old_picture_is_let_go_once_the_fade_is_over() {
    let mut rig = Rig::new();
    let (a, c) = (picture(50, 8), picture(200, 8));
    rig.play(&a, 8, 5);
    rig.pacer.bridge_to_next();
    rig.pacer.arm_crossfade(1_000);
    rig.play(&c, 8, 29);
    assert!(
        rig.pacer.standby_fill.as_ref().unwrap().cross.is_some(),
        "still fading"
    );
    rig.play_on(&c, 8, 5);
    assert!(
        rig.pacer.standby_fill.as_ref().unwrap().cross.is_none(),
        "let go"
    );
}
