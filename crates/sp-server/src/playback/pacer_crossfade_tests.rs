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
    /// #392: each boundary's blended picture's own layout (width, height,
    /// stride), `None` for a plain one.
    blend_layouts: Vec<Option<(u32, u32, u32)>>,
}

impl PacedSink for Rec {
    fn emit(&mut self, video: &PacedFrame, _audio: &[AudioFrame], _v: i64, _a: i64) {
        self.out.push((video.video.clone(), None));
        self.blend_layouts.push(None);
    }
    fn emit_blended(
        &mut self,
        video: &PacedFrame,
        blend: FrameBlend,
        _audio: &[AudioFrame],
        _v: i64,
        _a: i64,
    ) {
        self.blend_layouts
            .push(Some((blend.width, blend.height, blend.stride)));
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
    assert!(
        rig.pacer.standby_fill.as_ref().unwrap().bridge.is_none(),
        "#391 review: the picture let go"
    );
}

#[test]
fn no_slideshow_and_a_seek_cut_and_another_size_crossfades() {
    // A song's change (no bridge kept: `Part::bridges_a_switch`, #391):
    // the black pre-roll, no blend.
    let mut rig = Rig::new();
    let (a, c) = (picture(50, 8), picture(200, 8));
    rig.play(&a, 8, 5);
    rig.pacer.arm_crossfade(0);
    let counted = rig.pacer.preroll_counts();
    let mark = rig.rec.out.len();
    rig.play(&c, 8, 5);
    let out = rig.since(mark);
    assert!(out.iter().all(|(p, x)| !p.ptr_eq(&a) && x.is_none()));
    let black = out.iter().filter(|(p, _)| p.ptr_eq(&rig.black)).count() as u64;
    assert!(black >= 2, "the song's pre-roll is black: {black}");
    let now = rig.pacer.preroll_counts();
    assert_eq!(
        (now.black - counted.black, now.held - counted.held),
        (black, 0),
        "#391: the black pre-roll counted as black"
    );
    // #392 (SNV walk 15.12.2026: a photo into a 720p video cut to the
    // video's dark first picture): another size crossfades too, the old
    // picture blended in ITS OWN layout over the new one's pictures.
    let wide = picture(90, 12);
    rig.pacer.bridge_to_next();
    rig.pacer.arm_crossfade(1_000);
    let mark = rig.rec.out.len();
    rig.play(&wide, 12, 5);
    let out = rig.since(mark);
    let preroll = out.iter().take_while(|(p, _)| p.ptr_eq(&c)).count();
    assert!(
        preroll >= 2,
        "the pre-roll holds the old picture: {preroll}"
    );
    let item = &out[preroll..];
    assert!(item.len() >= 4, "the item's boundaries: {}", item.len());
    for (k, (p, x)) in item.iter().enumerate() {
        assert!(p.ptr_eq(&wide), "{k}: the new item's picture");
        let Some((old, w)) = x else {
            panic!("{k}: a cut, not a crossfade");
        };
        assert!(old.ptr_eq(&c), "{k}: blended toward the old picture");
        assert_eq!(Some(*w), cross_weight_q8(b(k as i64), SECOND), "{k}");
    }
    assert!(
        rig.rec.blend_layouts[mark + preroll..]
            .iter()
            .all(|l| *l == Some((8, 2, 8))),
        "the old picture keeps its own 8x2 layout: {:?}",
        &rig.rec.blend_layouts[mark + preroll..]
    );
    assert!(
        rig.pacer.standby_fill.as_ref().unwrap().cross.is_some(),
        "still fading (5 of 30 boundaries)"
    );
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
fn a_hand_switch_with_no_fade_holds_the_old_picture_and_cuts() {
    // #391: the slideshow off, a tap on the next photo: the old photo stays
    // up through the new item's pre-roll (never the standby black that
    // flashed the wall at every switch on 12.12.), and the new item's first
    // picture cuts in plain.
    let mut rig = Rig::new();
    let (a, c) = (picture(50, 8), picture(200, 8));
    rig.play(&a, 8, 10);
    rig.pacer.bridge_to_next();
    rig.pacer.arm_crossfade(0);
    let counted = rig.pacer.preroll_counts();
    let mark = rig.rec.out.len();
    rig.play(&c, 8, 10);
    let out = rig.since(mark);
    let preroll = out.len() - 10;
    let now = rig.pacer.preroll_counts();
    assert_eq!(
        (now.black - counted.black, now.held - counted.held),
        (0, preroll as u64),
        "the live gate's counter: no black boundary, every pre-roll boundary held"
    );
    assert!(preroll >= 2, "the pre-roll filled boundaries: {preroll}");
    for (k, (p, x)) in out[..preroll].iter().enumerate() {
        assert!(
            p.ptr_eq(&a),
            "{k}: the pre-roll holds the old photo, never the black"
        );
        assert!(x.is_none(), "{k}: nothing blended in the pre-roll");
    }
    for (k, (p, x)) in out[preroll..].iter().enumerate() {
        assert!(p.ptr_eq(&c), "{k}: the new photo");
        assert!(x.is_none(), "{k}: a cut, no fade asked");
    }
    assert!(
        rig.pacer.standby_fill.as_ref().unwrap().cross.is_none(),
        "the old photo is let go at the cut"
    );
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

#[test]
fn the_pre_roll_counts_reach_the_pacing_stats() {
    // #391: what `/api/v1/ndi/health` reads (`PacingStats.preroll_boundaries`).
    let mut rig = Rig::new();
    let (a, c) = (picture(50, 8), picture(200, 8));
    rig.play(&a, 8, 5);
    let first = rig.pacer.stats().preroll_boundaries;
    assert!(
        first.black >= 2 && first.held == 0,
        "a first Play's pre-roll is black: {first:?}"
    );
    rig.pacer.bridge_to_next();
    rig.pacer.arm_crossfade(0);
    rig.play(&c, 8, 5);
    let then = rig.pacer.stats().preroll_boundaries;
    assert_eq!(then.black, first.black, "a hand switch adds no black");
    assert!(then.held >= 2, "it held the photo before: {then:?}");
}

/// An item's pre-roll alone (ready on the 3rd poll): its decoder opened, but
/// none of its pictures went out yet.
fn preroll_only(rig: &mut Rig) {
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
}

/// `n` boundaries the item has no picture for (its producer behind).
fn starve(rig: &mut Rig, n: i64) {
    for _ in 0..n {
        let at = rig.pacer.next_boundary_100ns();
        rig.clk.set(at);
        rig.pacer.service(|| None, &mut rig.rec);
    }
}

#[test]
fn a_second_tap_before_the_first_item_showed_keeps_the_old_picture() {
    // Review: tap B, then tap C while B still opens. B's first picture never
    // went out, so the pacer has no last frame of B: C's pre-roll must hold
    // A, the picture still on the wall, never the black.
    let mut rig = Rig::new();
    let (a, c) = (picture(50, 8), picture(200, 8));
    rig.play(&a, 8, 10);
    rig.pacer.bridge_to_next(); // tap B
    rig.pacer.arm_crossfade(0);
    preroll_only(&mut rig); // B opened, C's Play read before its picture
    rig.pacer.bridge_to_next(); // tap C
    rig.pacer.arm_crossfade(0);
    let mark = rig.rec.out.len();
    rig.play(&c, 8, 5);
    let out = rig.since(mark);
    let preroll = out.len() - 5;
    assert!(
        preroll >= 1,
        "pre-roll boundaries: {preroll} of {}",
        out.len()
    );
    for (k, (p, _)) in out[..preroll].iter().enumerate() {
        assert!(p.ptr_eq(&a), "{k}: C's pre-roll holds A, never the black");
    }
}

#[test]
fn a_tap_right_after_a_seek_keeps_the_held_picture() {
    // Review: a seek takes the last frame into the refill's hold; a tap
    // before the seek's first new picture must bridge that held picture.
    let mut rig = Rig::new();
    let (a, c) = (picture(50, 8), picture(200, 8));
    rig.play(&a, 8, 10);
    rig.pacer.anchor_seek();
    rig.pacer.bridge_to_next();
    rig.pacer.arm_crossfade(0);
    let mark = rig.rec.out.len();
    rig.play(&c, 8, 5);
    let out = rig.since(mark);
    let preroll = out.len() - 5;
    assert!(preroll >= 2, "{preroll}");
    assert!(
        out[..preroll].iter().all(|(p, _)| p.ptr_eq(&a)),
        "the pre-roll holds the seek's held picture"
    );
}

#[test]
fn a_starved_boundary_of_a_bridged_item_keeps_the_old_picture() {
    // Review: a boundary the new item has no picture for yet (a Pause read
    // in its pre-roll, a slow producer) is filled with the old picture the
    // pre-roll held, never the black.
    let mut rig = Rig::new();
    let a = picture(50, 8);
    rig.play(&a, 8, 10);
    rig.pacer.bridge_to_next();
    rig.pacer.arm_crossfade(0);
    preroll_only(&mut rig);
    let mark = rig.rec.out.len();
    starve(&mut rig, 3);
    let out = rig.since(mark);
    assert!(!out.is_empty());
    assert!(
        out.iter().all(|(p, _)| p.ptr_eq(&a)),
        "the starved boundaries keep A"
    );
}

#[test]
fn a_stop_forgets_the_bridge() {
    // Review: an item that ends with no next one (a presentation in single
    // mode: the engine sends Stop = black) must go black at the Stop, never
    // show its last picture for another second.
    let mut rig = Rig::new();
    let a = picture(50, 8);
    rig.play(&a, 8, 5);
    rig.pacer.bridge_to_next();
    rig.pacer.forget_switch();
    let mark = rig.rec.out.len();
    rig.idle(3);
    assert!(
        rig.since(mark).iter().all(|(p, _)| p.ptr_eq(&rig.black)),
        "black at once"
    );
    assert!(rig.pacer.standby_fill.as_ref().unwrap().bridge.is_none());
    // An item whose open failed while its pre-roll held the old picture:
    // nothing armed is left to hold it (a GPU ring slot) in the retry wait.
    rig.play(&a, 8, 5);
    rig.pacer.bridge_to_next();
    rig.pacer.arm_crossfade(0);
    preroll_only(&mut rig);
    assert!(rig.pacer.standby_fill.as_ref().unwrap().cross.is_some());
    rig.pacer.forget_switch();
    assert!(rig.pacer.standby_fill.as_ref().unwrap().cross.is_none());
}

#[test]
fn only_a_presentation_item_takes_the_bridge() {
    use sp_core::presentation_trim::Part;
    // Review: a song's Play (no item) never holds the picture before it,
    // whatever bridge was left; an item's does, a cut at fade 0.
    let mut rig = Rig::new();
    let (a, c) = (picture(50, 8), picture(200, 8));
    rig.play(&a, 8, 5);
    rig.pacer.bridge_to_next();
    rig.pacer.arm_switch(&Part::default());
    assert!(rig.pacer.kept_picture().is_none(), "a song keeps nothing");
    let mark = rig.rec.out.len();
    rig.play(&c, 8, 5);
    assert!(
        rig.since(mark)
            .iter()
            .all(|(p, x)| !p.ptr_eq(&a) && x.is_none()),
        "a song: the black pre-roll"
    );
    rig.pacer.bridge_to_next();
    let item = Part {
        item: Some(3),
        ..Part::default()
    };
    rig.pacer.arm_switch(&item);
    let kept = rig.pacer.kept_picture().expect("a page keeps it up");
    assert!(kept.video.ptr_eq(&c));
    assert_eq!((kept.width, kept.height, kept.stride), (8, 2, 8));
    let mark = rig.rec.out.len();
    let d = picture(120, 8);
    rig.play(&d, 8, 5);
    let out = rig.since(mark);
    assert!(out[0].0.ptr_eq(&c), "an item: the old picture held");
    assert!(out.iter().all(|(_, x)| x.is_none()), "a cut at fade 0");
}

#[test]
fn a_seek_before_a_bridged_items_first_picture_keeps_the_old_picture() {
    // Review: tap B (A bridged), B's pre-roll held A, a seek before B's first
    // picture: the refill keeps A, and a tap right after bridges A too.
    let mut rig = Rig::new();
    let (a, c) = (picture(50, 8), picture(200, 8));
    rig.play(&a, 8, 10);
    rig.pacer.bridge_to_next();
    rig.pacer.arm_crossfade(0);
    preroll_only(&mut rig);
    rig.pacer.anchor_seek();
    let mark = rig.rec.out.len();
    starve(&mut rig, 3);
    let out = rig.since(mark);
    assert!(!out.is_empty());
    assert!(
        out.iter().all(|(p, _)| p.ptr_eq(&a)),
        "the refill keeps A, never black"
    );
    rig.pacer.bridge_to_next();
    rig.pacer.arm_crossfade(0);
    let mark = rig.rec.out.len();
    rig.play(&c, 8, 5);
    let out = rig.since(mark);
    let preroll = out.len() - 5;
    assert!(preroll >= 1, "{preroll}");
    assert!(
        out[..preroll].iter().all(|(p, _)| p.ptr_eq(&a)),
        "C's pre-roll holds A"
    );
}

#[test]
fn every_scope_end_keeps_or_forgets_the_picture() {
    use super::ScopeEnd;
    use sp_core::presentation_trim::Part;
    // Review: the pipeline's one call after each scope. An item (ended, or
    // the next one a Play brings) keeps the picture on the wall; a song
    // keeps nothing; a Stop or a failed decode forgets it.
    let item = Part {
        item: Some(3),
        ..Part::default()
    };
    let song = Part::default();
    let a = picture(50, 8);
    let bridged = |end: ScopeEnd<'_>| {
        let mut rig = Rig::new();
        rig.play(&a, 8, 5);
        rig.pacer.end_scope(end);
        let fill = rig.pacer.standby_fill.as_ref().unwrap();
        fill.bridge.as_ref().map(|b| b.picture.video.ptr_eq(&a))
    };
    assert_eq!(bridged(ScopeEnd::Ended(&item)), Some(true));
    assert_eq!(bridged(ScopeEnd::Replaced(&item)), Some(true));
    assert_eq!(bridged(ScopeEnd::Ended(&song)), None);
    assert_eq!(bridged(ScopeEnd::Replaced(&song)), None);
    let mut rig = Rig::new();
    rig.play(&a, 8, 5);
    rig.pacer.end_scope(ScopeEnd::Ended(&item));
    rig.pacer.end_scope(ScopeEnd::Stopped);
    assert!(
        rig.pacer.standby_fill.as_ref().unwrap().bridge.is_none(),
        "forgotten"
    );
}

#[test]
fn a_seeks_held_picture_is_let_go_at_its_first_new_picture() {
    // Review: the refill's held picture (a pooled frame or a ring slot) is
    // no longer needed once the seek's first new picture went out.
    let mut rig = Rig::new();
    let (a, c) = (picture(50, 8), picture(200, 8));
    rig.play(&a, 8, 5);
    rig.pacer.anchor_seek();
    assert!(rig.pacer.standby_fill.as_ref().unwrap().hold.is_some());
    let start = rig.pacer.next_boundary_100ns();
    let mut frames: VecDeque<PacedFrame> = (0..3).map(|k| frame(&c, 8, b(k))).collect();
    for k in 0..3 {
        rig.clk.set(start + b(k));
        rig.pacer.service(|| frames.pop_front(), &mut rig.rec);
    }
    assert!(rig.rec.out.last().unwrap().0.ptr_eq(&c));
    assert!(
        rig.pacer.standby_fill.as_ref().unwrap().hold.is_none(),
        "let go"
    );
}

#[test]
fn an_item_that_holds_its_end_keeps_its_last_picture_until_a_stop() {
    use super::{HELD_BRIDGE, ScopeEnd};
    use sp_core::presentation_trim::Part;
    // #392 gap 5: the held end's picture never runs out (the engine pauses
    // the item); a Stop forgets it, black at once.
    let mut rig = Rig::new();
    let a = picture(50, 8);
    rig.play(&a, 8, 5);
    let held = Part {
        item: Some(3),
        hold_end: true,
        ..Part::default()
    };
    rig.pacer.end_scope(ScopeEnd::Ended(&held));
    assert_eq!(
        rig.pacer
            .standby_fill
            .as_ref()
            .unwrap()
            .bridge
            .as_ref()
            .map(|b| b.left),
        Some(HELD_BRIDGE)
    );
    let mark = rig.rec.out.len();
    rig.idle(BRIDGE_BOUNDARIES as i64 * 4);
    assert!(
        rig.since(mark).iter().all(|(p, _)| p.ptr_eq(&a)),
        "it stands, past the bridge's second"
    );
    rig.pacer.end_scope(ScopeEnd::Stopped);
    let mark = rig.rec.out.len();
    rig.idle(3);
    assert!(rig.since(mark).iter().all(|(p, _)| p.ptr_eq(&rig.black)));
    // A replaced held item (a tap) is a plain bridge.
    rig.play(&a, 8, 5);
    rig.pacer.end_scope(ScopeEnd::Replaced(&held));
    assert_eq!(
        rig.pacer
            .standby_fill
            .as_ref()
            .unwrap()
            .bridge
            .as_ref()
            .map(|b| b.left),
        Some(BRIDGE_BOUNDARIES)
    );
}

#[test]
fn a_switch_with_nothing_on_the_wall_fades_the_item_in_from_black() {
    use super::ScopeEnd;
    use sp_core::presentation_trim::Part;
    // #392 (SNV walk 15.12.2026): a tap while the program showed black (a
    // video's natural end gone black, the first tap after the presentation
    // was cut to program) cut the photo in at full level, its 1 s crossfade
    // set. The black is the picture before it: `arm_switch` hands the item
    // its transition as a fade in from black (the producer darkens its
    // first pictures), and the pre-roll shows that black.
    let item = |xfade_ms| Part {
        item: Some(3),
        xfade_ms,
        ..Part::default()
    };
    let (a, c) = (picture(50, 8), picture(200, 8));
    let mut fresh = Rig::new();
    assert_eq!(
        fresh.pacer.arm_switch(&item(1_000)),
        1_000,
        "the pipeline's first Play"
    );
    let mut rig = Rig::new();
    rig.play(&a, 8, 5);
    rig.pacer.end_scope(ScopeEnd::Ended(&item(1_000)));
    rig.pacer.end_scope(ScopeEnd::Stopped);
    assert_eq!(
        rig.pacer.arm_switch(&item(1_000)),
        1_000,
        "after a video's end went black (single mode's Stop)"
    );
    let counted = rig.pacer.preroll_counts();
    let mark = rig.rec.out.len();
    rig.play(&c, 8, 5);
    let out = rig.since(mark);
    // The pre-roll's last service may be the item's first wait.
    let preroll = out.iter().take_while(|(p, _)| p.ptr_eq(&rig.black)).count();
    assert!(preroll >= 2, "{preroll}");
    assert!(
        out[preroll..].iter().all(|(p, _)| p.ptr_eq(&c)),
        "after the black pre-roll, the item's own pictures"
    );
    assert!(
        out[..preroll].iter().all(|(_, x)| x.is_none()),
        "the pre-roll shows the black it fades in from"
    );
    let now = rig.pacer.preroll_counts();
    assert_eq!(
        (now.black - counted.black, now.held - counted.held),
        (preroll as u64, 0)
    );
    assert!(
        out[preroll..].iter().all(|(_, x)| x.is_none()),
        "nothing blended here: its pictures come darkened"
    );
    rig.pacer.bridge_to_next();
    rig.idle(BRIDGE_BOUNDARIES as i64 + 1);
    assert_eq!(
        rig.pacer.arm_switch(&item(600)),
        600,
        "a bridge that ran out: black, by the item's own transition"
    );
    rig.play(&a, 8, 5);
    rig.pacer.bridge_to_next();
    assert_eq!(
        rig.pacer.arm_switch(&item(1_000)),
        0,
        "a picture kept up: the crossfade from it"
    );
    rig.play(&c, 8, 5);
    rig.pacer.end_scope(ScopeEnd::Stopped);
    assert_eq!(rig.pacer.arm_switch(&item(0)), 0, "a cut asked");
    assert_eq!(rig.pacer.arm_switch(&Part::default()), 0, "a song");
}
