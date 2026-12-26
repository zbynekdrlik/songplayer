use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use sp_decoder::h264::{DecodedPicture, H264Decoder};

use super::{Decode, MakeDecoder, UNIT_WAIT};
use crate::screen_share::ShareShared;
use crate::screen_share::tests::hello;
use crate::screen_share::video::AccessUnit;

/// A fake decoder: a unit `[w, h, fill]` is one `w × h` picture of `fill`;
/// `[0]` is refused.
pub(crate) struct Fake;

impl H264Decoder for Fake {
    fn decode(&mut self, au: &[u8], ts_100ns: i64) -> Result<Vec<DecodedPicture>, String> {
        match au {
            [0] => Err("refused".into()),
            [w, h, fill] => {
                let (w, h) = (u32::from(*w), u32::from(*h));
                Ok(vec![DecodedPicture {
                    nv12: vec![*fill; (w * h * 3 / 2) as usize],
                    width: w,
                    height: h,
                    ts_100ns,
                }])
            }
            _ => Ok(Vec::new()),
        }
    }
}

fn au(key: bool, ts_us: i64, data: &[u8]) -> AccessUnit {
    AccessUnit {
        key,
        ts_us,
        data: data.to_vec(),
    }
}

const NO_WAIT: Duration = Duration::from_millis(1);

#[test]
fn units_decode_into_pictures_stamped_in_microseconds() {
    let shared = ShareShared::default();
    let g = shared.claim(&hello("a", None)).unwrap();
    let made = Arc::new(AtomicUsize::new(0));
    let counted = made.clone();
    let make: Box<MakeDecoder> = Box::new(move || {
        counted.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(Fake) as Box<dyn H264Decoder>)
    });
    let mut d = Decode::new(&shared, &*make);
    assert!(!d.step(NO_WAIT), "nothing to decode");
    shared.push_video(g, au(true, 1_000, &[4, 2, 7]), 0);
    shared.push_video(g, au(false, 34_333, &[4, 2, 8]), 0);
    assert!(d.step(NO_WAIT));
    assert!(d.step(NO_WAIT));
    assert_eq!(made.load(Ordering::SeqCst), 1, "one decoder per session");
    let p = shared.video().take_due(1_000).unwrap();
    assert_eq!((p.ts_us, p.width, p.height), (1_000, 4, 2));
    assert_eq!(p.nv12[0], 7);
    // #364: a phone held upright is shown whole on the wall too, not cut to
    // its width like a song's picture.
    assert_eq!(p.nv12.place(), sp_core::fit::Place::Fit);
    let p = shared.video().take_due(34_333).unwrap();
    assert_eq!(p.nv12[0], 8);
    let f = shared.decode_figures().clone();
    assert_eq!(
        (f.pictures, f.decode_errors, f.video_size),
        (2, 0, Some((4, 2)))
    );
    // A new session gets a new decoder.
    shared.release(g);
    let g2 = shared.claim(&hello("b", None)).unwrap();
    shared.push_video(g2, au(true, 0, &[2, 2, 1]), 0);
    assert!(d.step(NO_WAIT));
    assert_eq!(made.load(Ordering::SeqCst), 2);
}

#[test]
fn a_refused_unit_is_counted_and_decoding_goes_on() {
    let shared = ShareShared::default();
    let g = shared.claim(&hello("a", None)).unwrap();
    let make: Box<MakeDecoder> = Box::new(|| Ok(Box::new(Fake) as Box<dyn H264Decoder>));
    let mut d = Decode::new(&shared, &*make);
    shared.push_video(g, au(true, 0, &[0]), 0);
    shared.push_video(g, au(false, 10, &[2, 2, 3]), 0);
    shared.push_video(g, au(false, 20, &[1, 1]), 0);
    for _ in 0..3 {
        assert!(d.step(NO_WAIT));
    }
    let f = shared.decode_figures().clone();
    assert_eq!((f.decode_errors, f.pictures), (1, 1));
    let video = (shared.status().needs_key, shared.status().keys_done);
    assert_eq!(video, (true, 1), "its key unit was refused");
    shared.push_video(g, au(true, 30, &[2, 2, 3]), 0);
    assert!(d.step(NO_WAIT));
    let video = (shared.status().needs_key, shared.status().keys_done);
    assert_eq!(video, (false, 2));
    let logged: Vec<u64> = (1..=250).filter(|&n| super::is_logged(n)).collect();
    assert_eq!(logged, [1, 101, 201]);
}

#[test]
fn a_decoder_that_cannot_be_made_is_tried_once_a_session() {
    let shared = ShareShared::default();
    let g = shared.claim(&hello("a", None)).unwrap();
    let tries = Arc::new(AtomicUsize::new(0));
    let counted = tries.clone();
    let make: Box<MakeDecoder> = Box::new(move || {
        counted.fetch_add(1, Ordering::SeqCst);
        Err("no decoder".into())
    });
    let mut d = Decode::new(&shared, &*make);
    for k in 0..3 {
        shared.push_video(g, au(true, k, &[2, 2, 1]), 0);
        assert!(d.step(NO_WAIT));
    }
    assert_eq!(tries.load(Ordering::SeqCst), 1);
    assert_eq!(shared.decode_figures().decode_errors, 1);
    assert!(!shared.status().needs_key, "no key unit would help");
    assert_eq!(shared.decode_figures().pictures, 0);
    shared.release(g);
    let g2 = shared.claim(&hello("b", None)).unwrap();
    shared.push_video(g2, au(true, 0, &[2, 2, 1]), 0);
    d.step(NO_WAIT);
    assert_eq!(tries.load(Ordering::SeqCst), 2);
}

/// Ends its session and starts the next one while it decodes.
struct Slow(Arc<ShareShared>);

impl H264Decoder for Slow {
    fn decode(&mut self, au: &[u8], ts_100ns: i64) -> Result<Vec<DecodedPicture>, String> {
        self.0.release(1);
        self.0.claim(&hello("next", None)).unwrap();
        Fake.decode(au, ts_100ns)
    }
}

#[test]
fn a_picture_whose_session_ended_while_it_was_decoded_is_dropped() {
    let shared = Arc::new(ShareShared::default());
    let g = shared.claim(&hello("a", None)).unwrap();
    let held = shared.clone();
    let make: Box<MakeDecoder> =
        Box::new(move || Ok(Box::new(Slow(held.clone())) as Box<dyn H264Decoder>));
    let mut d = Decode::new(&shared, &*make);
    shared.push_video(g, au(true, 9_000_000, &[2, 2, 1]), 0);
    assert!(d.step(NO_WAIT));
    assert_eq!(shared.session().unwrap().name, "next");
    assert_eq!(
        shared.video().decoded(),
        0,
        "it would hold the next session's back"
    );
    assert_eq!(shared.decode_figures().pictures, 0);
}

#[test]
fn a_picture_larger_than_any_accepted_hello_is_refused() {
    struct Big(u32, u32);
    impl H264Decoder for Big {
        fn decode(&mut self, _: &[u8], ts_100ns: i64) -> Result<Vec<DecodedPicture>, String> {
            Ok(vec![DecodedPicture {
                nv12: Vec::new(),
                width: self.0,
                height: self.1,
                ts_100ns,
            }])
        }
    }
    for (w, h, errors) in [(4_096, 4_096, 0), (4_098, 2, 1), (2, 4_098, 1)] {
        let shared = ShareShared::default();
        let g = shared.claim(&hello("a", None)).unwrap();
        let make: Box<MakeDecoder> =
            Box::new(move || Ok(Box::new(Big(w, h)) as Box<dyn H264Decoder>));
        let mut d = Decode::new(&shared, &*make);
        shared.push_video(g, au(true, 0, &[1]), 0);
        d.step(NO_WAIT);
        assert_eq!(shared.decode_figures().decode_errors, errors, "{w}x{h}");
        assert_eq!(shared.video().decoded() as u64, 1 - errors, "{w}x{h}");
    }
}

/// Refuses every unit (a decoder that broke).
struct Broken;

impl H264Decoder for Broken {
    fn decode(&mut self, _: &[u8], _: i64) -> Result<Vec<DecodedPicture>, String> {
        Err("broken".into())
    }
}

/// #360 review: a decoder that keeps refusing gave no picture until the
/// sharer started over.
#[test]
fn a_key_unit_after_a_refusal_gets_a_new_decoder() {
    let shared = ShareShared::default();
    let g = shared.claim(&hello("a", None)).unwrap();
    let made = Arc::new(AtomicUsize::new(0));
    let counted = made.clone();
    // The first breaks, the second cannot be made, the third works.
    let make: Box<MakeDecoder> = Box::new(move || match counted.fetch_add(1, Ordering::SeqCst) {
        0 => Ok(Box::new(Broken) as Box<dyn H264Decoder>),
        1 => Err("busy".into()),
        _ => Ok(Box::new(Fake) as Box<dyn H264Decoder>),
    });
    let mut d = Decode::new(&shared, &*make);
    let mut step = |key, ts| {
        shared.push_video(g, au(key, ts, &[2, 2, 1]), 0);
        assert!(d.step(NO_WAIT));
        let f = shared.decode_figures();
        (made.load(Ordering::SeqCst), f.decode_errors, f.pictures)
    };
    assert_eq!(step(true, 0), (1, 1, 0));
    assert_eq!(step(false, 1), (1, 2, 0), "only a key unit stands alone");
    assert_eq!(step(true, 2), (2, 3, 0), "the old one is kept");
    assert_eq!(step(true, 3), (3, 3, 1));
    assert_eq!(step(true, 4), (3, 3, 2), "one that works is kept");
}

#[test]
fn the_loop_decodes_until_it_is_stopped() {
    let shared = Arc::new(ShareShared::default());
    let s2 = shared.clone();
    let t = std::thread::spawn(move || {
        let make: Box<MakeDecoder> = Box::new(|| Ok(Box::new(Fake) as Box<dyn H264Decoder>));
        super::run_decode_loop(&s2, &*make);
    });
    let wait = |what: &str, done: &dyn Fn() -> bool| {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !done() {
            assert!(std::time::Instant::now() < deadline, "{what}");
            std::thread::sleep(UNIT_WAIT / 10);
        }
    };
    let g = shared.claim(&hello("a", None)).unwrap();
    shared.push_video(g, au(true, 0, &[2, 2, 1]), 0);
    wait("no picture", &|| shared.decode_figures().pictures == 1);
    shared.stop();
    wait("the loop did not stop", &|| t.is_finished());
    t.join().unwrap();
}
