//! Tests of the operator's picture of a page (#415).

use super::*;
#[cfg(not(windows))]
use crate::web_host::feed::TextureSet;
#[cfg(not(windows))]
use std::sync::atomic::{AtomicUsize, Ordering};

/// The size and the points.
fn made(picture: &Nv12, max_width: u32) -> Option<(u16, u16, Vec<u8>)> {
    // One that was used before.
    let mut room = Room {
        rgb: vec![7; 5],
        columns: vec![(1, 2, 3)],
        ..Room::default()
    };
    small(picture, max_width, &mut room).map(|(w, h)| (w, h, room.rgb))
}

/// `width`×`height` of one colour.
fn plain(width: u32, height: u32, [y, cb, cr]: [u8; 3]) -> Nv12 {
    let points = (width * height) as usize;
    let mut bytes = vec![y; points];
    bytes.extend([cb, cr].repeat(points / 4));
    Nv12 {
        width,
        height,
        bytes,
    }
}

fn near(got: &[u8], want: [u8; 3]) -> bool {
    got.iter().zip(want).all(|(g, w)| g.abs_diff(w) <= 2)
}

#[test]
fn the_colours_are_the_pages() {
    for (yuv, rgb) in [
        ([235, 128, 128], [255, 255, 255]),
        ([16, 128, 128], [0, 0, 0]),
        ([63, 102, 240], [255, 0, 0]),
        ([173, 42, 26], [0, 255, 0]),
        ([32, 240, 118], [0, 0, 255]),
    ] {
        let (w, h, out) = made(&plain(8, 4, yuv), 1_280).unwrap();
        assert_eq!((w, h, out.len()), (8, 4, 96));
        assert!(near(&out[..3], rgb), "{rgb:?}: {:?}", &out[..3]);
        assert!(near(&out[93..], rgb), "{rgb:?}: {:?}", &out[93..]);
    }
}

#[test]
fn a_colour_is_rounded_to_the_nearest() {
    // 130.375 and 126.883 (BT.709, limited range).
    for (y, grey) in [(128, 130), (125, 127)] {
        let (_, _, out) = made(&plain(8, 4, [y, 128, 128]), 8).unwrap();
        assert_eq!(out[..3], [grey; 3], "{y}");
    }
}

#[test]
fn each_colour_stays_where_it_is() {
    // Four fields: red, green / blue, white.
    let fields = [
        [63, 102, 240],
        [173, 42, 26],
        [32, 240, 118],
        [235, 128, 128],
    ];
    let (w, h) = (32, 16);
    let field = |x: usize, y: usize| fields[usize::from(y >= h / 2) * 2 + usize::from(x >= w / 2)];
    let mut bytes: Vec<u8> = (0..w * h).map(|i| field(i % w, i / w)[0]).collect();
    for i in 0..w * h / 4 {
        let [_, cb, cr] = field(i % (w / 2) * 2, i / (w / 2) * 2);
        bytes.extend([cb, cr]);
    }
    let picture = Nv12 {
        width: 32,
        height: 16,
        bytes,
    };
    for max_width in [32, 16] {
        let (ow, oh, rgb) = made(&picture, max_width).unwrap();
        let (ow, oh) = (usize::from(ow), usize::from(oh));
        for y in 0..oh {
            for x in 0..ow {
                let (right, below) = (x >= ow / 2, y >= oh / 2);
                let want = match (right, below) {
                    (false, false) => [255, 0, 0],
                    (true, false) => [0, 255, 0],
                    (false, true) => [0, 0, 255],
                    (true, true) => [255; 3],
                };
                let at = (y * ow + x) * 3;
                assert!(
                    near(&rgb[at..at + 3], want),
                    "{x},{y}: {:?}",
                    &rgb[at..at + 3]
                );
            }
        }
    }
}

#[test]
fn a_smaller_picture_is_smoothed_and_keeps_its_shape() {
    // Stripes one point wide: half the size is grey, not one of the two.
    let mut stripes = plain(16, 8, [16, 128, 128]);
    for (i, y) in stripes.bytes[..128].iter_mut().enumerate() {
        *y = if i % 2 == 0 { 235 } else { 16 };
    }
    let (w, h, out) = made(&stripes, 8).unwrap();
    assert_eq!((w, h), (8, 4));
    assert!(out.iter().all(|v| v.abs_diff(128) <= 2), "{out:?}");
    // At its own size nothing is smoothed.
    let (.., same) = made(&stripes, 16).unwrap();
    assert!(near(&same[..3], [255; 3]) && near(&same[3..6], [0; 3]));
    // Slido's strip.
    let strip = made(&plain(1_920, 700, [90, 128, 128]), LAN.max_width).unwrap();
    assert_eq!((strip.0, strip.1), (1_280, 467));
    assert!(made(&plain(16, 8, [0; 3]), 0).is_none());
    let mut short = plain(16, 8, [0; 3]);
    short.bytes.pop();
    assert!(made(&short, 8).is_none());
}

#[test]
fn a_place_lies_between_its_two_lines() {
    assert_eq!(between(0, 4, 4), (0, 1, 0));
    assert_eq!(between(3, 4, 4), (3, 3, 0));
    assert_eq!(between(0, 2, 4), (0, 1, 128));
    assert_eq!(between(1, 2, 4), (2, 3, 128));
    // 1.5 to 1: the middle of the second one is at 1.75 lines.
    assert_eq!(between(1, 2, 3), (1, 2, 192));
}

#[test]
fn the_jpeg_is_one() {
    let mut room = Room::default();
    assert!(jpeg(&plain(64, 32, [90, 128, 128]), TUNNEL, &mut room));
    let packed = &room.jpeg;
    assert_eq!(packed[..2], [0xFF, 0xD8]);
    assert_eq!(packed[packed.len() - 2..], [0xFF, 0xD9]);
}

#[test]
fn a_packed_picture_answers_until_the_next_one_is_due() {
    let ms = Duration::from_millis;
    let (one, two) = ((1, 5, 50), (1, 6, 60));
    assert!(is_answer(one, ms(60_000), one, LAN), "a still page");
    assert!(is_answer(one, ms(24), two, LAN));
    assert!(!is_answer(one, ms(25), two, LAN));
    assert!(is_answer(one, ms(74), two, TUNNEL));
    assert!(!is_answer(one, ms(75), two, TUNNEL));
    assert!(!is_answer(one, ms(0), (2, 5, 50), LAN), "another page");
}

/// Two browsers look at one page: one thread, one reader, and a picture is
/// packed once for both.
#[cfg(not(windows))]
#[tokio::test]
async fn all_views_share_the_thread_and_its_pictures() {
    static MADE: AtomicUsize = AtomicUsize::new(0);
    static READ: AtomicUsize = AtomicUsize::new(0);
    static BUFFERS: AtomicUsize = AtomicUsize::new(0);
    struct Counts;
    impl ReadPage for Counts {
        fn read(&mut self, shown: &Shown, picture: &mut Nv12) -> bool {
            READ.fetch_add(1, Ordering::Relaxed);
            if picture.bytes.is_empty() {
                BUFFERS.fetch_add(1, Ordering::Relaxed);
            }
            (picture.width, picture.height) = (16, 8);
            picture.bytes.resize(192, 90);
            shown.slot == 0
        }
    }
    let reader: fn() -> Box<dyn ReadPage> = || {
        MADE.fetch_add(1, Ordering::Relaxed);
        Box::new(Counts)
    };
    let host = WebHost::default();
    let (a, b) = (host.eyes(reader), host.eyes(reader));
    assert!(Arc::ptr_eq(&a, &b));
    let feed = Arc::<Feed>::default();
    assert!(newest(&feed).is_none());
    feed.textures(TextureSet {
        set: 1,
        width: 16,
        height: 8,
        pixels: sp_web::protocol::Pixels::Bgra8,
        adapter: 1,
        textures: vec![1, 2],
    });
    let paint = |slot, at_100ns| {
        feed.picture(sp_web::protocol::Picture {
            set: 1,
            slot,
            at_100ns,
        });
        newest(&feed).unwrap()
    };
    let (which, shown) = paint(0, 40);
    assert_eq!((which.1, which.2), (1, 40));
    let first = a.look(which, shown.clone(), LAN).await.unwrap();
    assert_eq!((first.which, &first.jpeg[..2]), (which, &[0xFF, 0xD8][..]));
    assert_eq!(b.look(which, shown.clone(), LAN).await, Some(first.clone()));
    assert_eq!(READ.load(Ordering::Relaxed), 1);
    // Another quality is another picture; then each has its own.
    let far = b.look(which, shown.clone(), TUNNEL).await.unwrap();
    assert_eq!(READ.load(Ordering::Relaxed), 2);
    assert_eq!(a.look(which, shown.clone(), TUNNEL).await, Some(far));
    assert_eq!(a.look(which, shown, LAN).await, Some(first));
    assert_eq!(READ.load(Ordering::Relaxed), 2);
    tokio::time::sleep(Duration::from_millis(30)).await;
    let (which, shown) = paint(0, 41);
    assert_eq!(a.look(which, shown, LAN).await.unwrap().which, which);
    tokio::time::sleep(Duration::from_millis(30)).await;
    let (which, shown) = paint(1, 42);
    assert_eq!(a.look(which, shown, LAN).await, None, "the host holds it");
    assert_eq!(MADE.load(Ordering::Relaxed), 1);
    assert_eq!(BUFFERS.load(Ordering::Relaxed), 1, "one buffer for all");
    drop((a, b));
    host.eyes(reader);
    assert!(
        host.views().upgrade().is_none(),
        "it ends with the last view"
    );
}

#[test]
fn the_packing_has_its_room_before_it_goes_to_the_background() {
    let mut room = Room::default();
    let mut picture = plain(1_920, 1_080, [90, 128, 128]);
    // The hardest to pack.
    for (n, byte) in picture.bytes.iter_mut().enumerate() {
        *byte = (n * 7_919 % 251) as u8;
    }
    let sizes = |room: &Room| {
        let Room { columns, rgb, jpeg } = room;
        [columns.capacity(), rgb.capacity(), jpeg.capacity()]
    };
    room.make(&picture, LAN.max_width);
    let made = sizes(&room);
    assert_eq!(made, [1_280, 1_280 * 720 * 3, 1_280 * 720 * 3]);
    for _ in 0..2 {
        room.make(&picture, LAN.max_width);
        assert!(jpeg(&picture, LAN, &mut room));
        assert_eq!(sizes(&room), made, "nothing grew");
    }
    assert!(room.jpeg.len() > 100_000);
    let of = |width, height| Nv12 {
        width,
        height,
        ..Nv12::default()
    };
    assert_eq!(small_size(&of(0, 4), 8), (0, 0));
    assert_eq!(small_size(&of(4, 0), 8), (0, 0));
    assert_eq!(small_size(&of(4, 4), 0), (0, 0));
    assert_eq!(small_size(&of(4_000, 1), 8), (8, 1));
    let nothing = Nv12::default();
    room.make(&nothing, LAN.max_width);
    assert!(!jpeg(&nothing, LAN, &mut room));
}

/// Its last line has no colours of its own.
#[test]
fn a_page_of_an_odd_height_has_a_picture() {
    let (w, h, out) = made(&plain(8, 3, [128, 128, 128]), 8).unwrap();
    assert_eq!((w, h), (8, 3));
    assert_eq!(out, [130; 72]);
}
